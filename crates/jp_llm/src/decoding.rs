//! Request-local instructions for decoding JSON a provider generated under a
//! strict schema.
//!
//! A strict encoding can require a property the source schema leaves optional,
//! adding `null` to its accepted values to stand for leaving it out.
//! [`SchemaDecoding`] records where it did, and removes those `null`s again so
//! the JSON matches the source schema.
//!
//! Providers attach a plan to a tool call's start, and to each chunk of a
//! structured response.
//! The event builder applies it to the completed JSON before constructing the
//! tool call request or the structured response.

use std::{
    collections::{BTreeMap, BTreeSet},
    mem,
    sync::Arc,
};

use futures::StreamExt as _;
use serde_json::{Map, Value};
use tracing::trace;

use crate::{
    EventStream,
    event::{Event, EventPart, ToolCallPart},
};

/// Removes the `null` placeholders a provider's schema encoding introduced.
///
/// This is transient request state, not part of a persisted event.
/// Values the plan does not name are left as generated, explicit `null`s
/// included.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SchemaDecoding {
    /// The plan for the whole document.
    pub(crate) root: Plan,

    /// The plans of the nodes a `$ref` points to, keyed by the pointer's
    /// unescaped segments.
    pub(crate) definitions: BTreeMap<Vec<String>, Plan>,
}

/// What to decode at one position of a value.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Plan {
    /// The properties whose `null` stands for leaving them out.
    pub omit_null: Vec<String>,

    /// The plans for the values of these properties.
    pub properties: BTreeMap<String, Plan>,

    /// The plan for every array item.
    pub items: Option<Box<Plan>>,

    /// The definition whose plan also applies here.
    pub reference: Option<Vec<String>>,

    /// The branches of a union, one of which applies: the one the value's shape
    /// matches.
    pub branches: Vec<Branch>,
}

/// One branch of a union, with the shape a value matching it takes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Branch {
    pub shape: Shape,
    pub plan: Plan,
}

/// The shape of the JSON a strict branch generates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Shape {
    /// An object with exactly these keys, as a strict object requires them all.
    Object(BTreeSet<String>),

    /// An array.
    Array,

    /// A string, number, boolean, or `null`.
    Scalar,

    /// A shape the branch does not fix, such as one of a nested union's.
    Any,
}

impl Shape {
    fn matches(&self, value: &Value) -> bool {
        match (self, value) {
            (Self::Any, _)
            | (Self::Array, Value::Array(_))
            | (Self::Scalar, Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)) => {
                true
            }
            (Self::Object(keys), Value::Object(object)) => {
                keys.len() == object.len() && object.keys().all(|key| keys.contains(key))
            }
            _ => false,
        }
    }
}

impl Plan {
    pub(crate) fn is_empty(&self) -> bool {
        self.omit_null.is_empty()
            && self.properties.is_empty()
            && self.items.is_none()
            && self.reference.is_none()
            && self.branches.is_empty()
    }

    /// Drop what decodes nothing: references to definitions outside `live`, and
    /// empty children.
    ///
    /// Returns whether anything is left.
    fn prune(&mut self, live: &BTreeSet<Vec<String>>) -> bool {
        if self
            .reference
            .as_ref()
            .is_some_and(|pointer| !live.contains(pointer))
        {
            self.reference = None;
        }
        self.properties.retain(|_, plan| plan.prune(live));
        if self.items.as_mut().is_some_and(|items| !items.prune(live)) {
            self.items = None;
        }
        let mut decodes = false;
        for branch in &mut self.branches {
            decodes |= branch.plan.prune(live);
        }
        if !decodes {
            self.branches.clear();
        }

        !self.is_empty()
    }

    /// The definitions this plan reaches through a reference.
    fn references(&self, into: &mut BTreeSet<Vec<String>>) {
        into.extend(self.reference.iter().cloned());
        for plan in self.properties.values() {
            plan.references(into);
        }
        if let Some(items) = &self.items {
            items.references(into);
        }
        for branch in &self.branches {
            branch.plan.references(into);
        }
    }

    /// Whether the plan decodes something, without a reference to follow.
    fn decodes_directly(&self) -> bool {
        !self.omit_null.is_empty()
            || self.properties.values().any(Self::decodes_directly)
            || self
                .items
                .as_ref()
                .is_some_and(|items| items.decodes_directly())
            || self
                .branches
                .iter()
                .any(|branch| branch.plan.decodes_directly())
    }
}

impl SchemaDecoding {
    /// A decoding with `root`'s plan and the `definitions` its references
    /// reach, dropping what decodes nothing.
    pub(crate) fn new(root: Plan, definitions: BTreeMap<Vec<String>, Plan>) -> Self {
        let mut decoding = Self { root, definitions };
        decoding.prune();
        decoding
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.root.is_empty()
    }

    /// Keep only the definitions that decode something, directly or through a
    /// reference to one that does.
    fn prune(&mut self) {
        let mut live: BTreeSet<Vec<String>> = self
            .definitions
            .iter()
            .filter(|(_, plan)| plan.decodes_directly())
            .map(|(pointer, _)| pointer.clone())
            .collect();

        // A definition referring to a live one is live too; repeat until no
        // definition joins.
        loop {
            let joined: Vec<Vec<String>> = self
                .definitions
                .iter()
                .filter(|(pointer, _)| !live.contains(*pointer))
                .filter(|(_, plan)| {
                    let mut reached = BTreeSet::new();
                    plan.references(&mut reached);
                    reached.iter().any(|pointer| live.contains(pointer))
                })
                .map(|(pointer, _)| pointer.clone())
                .collect();
            if joined.is_empty() {
                break;
            }
            live.extend(joined);
        }

        self.definitions.retain(|pointer, _| live.contains(pointer));
        for plan in self.definitions.values_mut() {
            plan.prune(&live);
        }
        self.root.prune(&live);
    }

    /// Decode a tool call's arguments.
    pub(crate) fn apply_object(&self, arguments: &mut Map<String, Value>) {
        let mut value = Value::Object(mem::take(arguments));
        self.apply(&mut value);
        if let Value::Object(decoded) = value {
            *arguments = decoded;
        }
    }

    /// Decode a whole generated value, such as a structured response.
    pub(crate) fn apply(&self, value: &mut Value) {
        self.apply_plan(&self.root, value, &mut vec![]);
    }

    /// Apply `plan` to `value`.
    ///
    /// `seen` holds the references already followed at this position of the
    /// value, so a definition that refers to itself without nesting stops.
    fn apply_plan<'a>(&'a self, plan: &'a Plan, value: &mut Value, seen: &mut Vec<&'a [String]>) {
        // Choose the branch before removing anything, while an object still
        // has every key its strict branch required.
        let branch = Self::branch_for(plan, value);

        if let Some(pointer) = &plan.reference
            && !seen.contains(&pointer.as_slice())
            && let Some(target) = self.definitions.get(pointer)
        {
            seen.push(pointer);
            self.apply_plan(target, value, seen);
            seen.pop();
        }
        if let Some(branch) = branch {
            self.apply_plan(branch, value, seen);
        }

        self.apply_to_children(plan, value);
    }

    /// Decode what `plan` says of `value`'s own properties or items.
    fn apply_to_children(&self, plan: &Plan, value: &mut Value) {
        match value {
            Value::Object(object) => {
                for name in &plan.omit_null {
                    if object.get(name) == Some(&Value::Null) {
                        trace!(property = name, "Omitting null placeholder.");
                        object.remove(name);
                    }
                }
                for (name, property) in &plan.properties {
                    if let Some(value) = object.get_mut(name) {
                        self.apply_plan(property, value, &mut vec![]);
                    }
                }
            }
            Value::Array(values) => {
                let Some(items) = &plan.items else {
                    return;
                };
                for value in values {
                    self.apply_plan(items, value, &mut vec![]);
                }
            }
            _ => {}
        }
    }

    /// The plan of the union branch `value` belongs to, when it is certain.
    ///
    /// A value matching several branches belongs to none of them, unless they
    /// all decode it the same way: a `null` that stands for an omission in one
    /// branch may be a value another branch accepts.
    fn branch_for<'a>(plan: &'a Plan, value: &Value) -> Option<&'a Plan> {
        let mut matching = plan
            .branches
            .iter()
            .filter(|branch| branch.shape.matches(value))
            .map(|branch| &branch.plan);
        let first = matching.next()?;

        matching.all(|other| other == first).then_some(first)
    }
}

/// Decoding plans for the tools and the structured response of one provider
/// request.
#[derive(Debug, Default)]
pub(crate) struct SchemaDecoders {
    tools: BTreeMap<String, Arc<SchemaDecoding>>,
    output: Option<Arc<SchemaDecoding>>,
}

impl SchemaDecoders {
    pub(crate) fn insert(&mut self, name: &str, plan: SchemaDecoding) {
        if !plan.is_empty() {
            self.tools.insert(name.to_owned(), Arc::new(plan));
        }
    }

    /// Decode the structured response with `plan`.
    pub(crate) fn set_output(&mut self, plan: SchemaDecoding) {
        self.output = (!plan.is_empty()).then(|| Arc::new(plan));
    }

    /// Attach plans without buffering or changing generated chunks.
    pub(crate) fn attach(self, stream: EventStream) -> EventStream {
        stream
            .map(move |mut event| {
                if let Ok(Event::Part { part, .. }) = &mut event {
                    match part {
                        EventPart::ToolCall(ToolCallPart::Start { name, decoding, .. }) => {
                            *decoding = self.tools.get(name).cloned();
                        }
                        EventPart::Structured { decoding, .. } => {
                            decoding.clone_from(&self.output);
                        }
                        EventPart::Message(_)
                        | EventPart::Reasoning(_)
                        | EventPart::ToolCall(ToolCallPart::ArgumentChunk(_)) => {}
                    }
                }
                event
            })
            .boxed()
    }
}

#[cfg(test)]
#[path = "decoding_tests.rs"]
mod tests;
