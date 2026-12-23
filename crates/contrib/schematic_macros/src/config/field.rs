use proc_macro2::{Literal, TokenStream};
use quote::{ToTokens, TokenStreamExt, quote};

use crate::common::{Field, FieldValue};

impl Field<'_> {
    pub fn generate_default_value(&self) -> TokenStream {
        self.value_type
            .generate_default_value(&self.args, self.is_nullable(), self.is_required())
    }

    pub fn generate_empty_value(&self) -> TokenStream {
        self.value_type.generate_empty_value()
    }

    pub fn generate_is_empty(&self) -> TokenStream {
        let key = self.get_field_key();

        if let Some(func) = &self.args.is_empty {
            quote! { #func(&self.#key) }
        } else if (self.is_nested() || self.is_container()) && !self.is_nullable() {
            quote! { self.#key.is_empty() }
        } else {
            quote! { self.#key.is_none() }
        }
    }

    #[cfg(not(feature = "env"))]
    pub fn generate_env_statement(&self) -> Option<TokenStream> {
        None
    }

    #[cfg(feature = "env")]
    pub fn generate_env_statement(&self) -> Option<TokenStream> {
        let key = self.get_field_key();

        if self.is_nested() {
            return self
                .value_type
                .generate_env_value(&self.args, "")
                .map(|value| quote! { partial.#key = #value; });
        }

        let Some(env_key) = self.get_env_var() else {
            assert!(
                self.args.parse_env.is_none(),
                "Cannot use `parse_env` without `env` or a parent `env_prefix`."
            );

            return None;
        };

        self.value_type
            .generate_env_value(&self.args, &env_key)
            .map(|value| quote! { partial.#key = #value; })
    }

    pub fn generate_finalize_statement(&self) -> TokenStream {
        let key = self.get_field_key();

        match (&self.value_type, &self.args.transform) {
            (FieldValue::Value { .. }, None) => quote! {},
            (FieldValue::Value { .. }, Some(func)) => {
                quote! {
                    if let Some(data) = partial.#key {
                        partial.#key = Some(#func(data, context)?);
                    }
                }
            }
            (field, func) => {
                let (value, nullable) = match field {
                    FieldValue::NestedList {
                        collection_info, ..
                    } => {
                        // Without a transform, finalize items in-place via
                        // DerefMut so the collection wrapper's metadata is
                        // preserved (e.g. MergeableVec variant/strategy).
                        if func.is_none() {
                            let stmt = quote! {
                                let inner: &mut Vec<_> = &mut partial.#key;
                                let taken = std::mem::take(inner);
                                let mut finalized = Vec::with_capacity(taken.len());
                                for value in taken {
                                    finalized.push(value.finalize(context)?);
                                }
                                *inner = finalized;
                            };
                            return if collection_info.optional {
                                quote! {
                                    if partial.#key.is_some() {
                                        #stmt
                                    }
                                }
                            } else {
                                stmt
                            };
                        }
                        (
                            Some(field.map_data(&quote! { value.finalize(context)? })),
                            collection_info.optional,
                        )
                    }
                    FieldValue::NestedMap {
                        collection_info, ..
                    } => (
                        Some(field.map_data(&quote! { value.finalize(context)? })),
                        collection_info.optional,
                    ),
                    FieldValue::NestedValue { info, .. } => {
                        let finalized = if info.boxed {
                            quote! { Box::new((*data).finalize(context)?) }
                        } else {
                            quote! { data.finalize(context)? }
                        };
                        (Some(field.map_data(&finalized)), info.optional)
                    }
                    FieldValue::Value { .. } => unreachable!(),
                };

                if let Some(func) = func {
                    if nullable {
                        quote! {
                            if let Some(data) = partial.#key {
                                partial.#key = Some(#func(data, context)?);
                            }
                        }
                    } else {
                        quote! {
                            let data = partial.#key;
                            partial.#key = #func(#value, context)?;
                        }
                    }
                } else if nullable {
                    quote! {
                        if let Some(data) = partial.#key {
                            partial.#key = Some(#value);
                        }
                    }
                } else {
                    quote! {
                        let data = partial.#key;
                        partial.#key = #value;
                    }
                }
            }
        }
    }

    pub fn generate_from_partial_value(&self) -> TokenStream {
        let key = self.get_field_key();
        let key_quoted = self.get_path_segment();

        #[allow(clippy::collapsible_else_if)]
        if matches!(self.value_type, FieldValue::Value { .. }) {
            // A `partial_via` field stores the via type in the partial and its
            // own type in the resolved config, so the value converts on the way
            // out. The conversion wraps the *inner* access, before any boxing,
            // since it is the value that changes type and not its container.
            let via = self.args.partial_via.is_some();
            let convert = |value: TokenStream| {
                if via {
                    quote! { Into::into(#value) }
                } else {
                    value
                }
            };

            if self.value_type.is_outer_boxed() {
                if self.is_nullable() {
                    let inner = convert(quote! { value });
                    quote! { partial.#key.map(|value| Box::new(#inner)) }
                } else {
                    let inner = if !via {
                        quote! { partial.#key }
                    } else if self.is_required() {
                        convert(Self::generate_required_value(&key, &key_quoted))
                    } else {
                        convert(quote! { partial.#key.unwrap_or_default() })
                    };
                    quote! { Box::new(#inner) }
                }
            } else {
                if self.is_nullable() {
                    // Use optional values as-is as they're already wrapped in `Option`
                    if via {
                        quote! { partial.#key.map(Into::into) }
                    } else {
                        quote! { partial.#key }
                    }
                } else if self.is_required() {
                    // Trigger a validation error if the value is missing
                    convert(Self::generate_required_value(&key, &key_quoted))
                } else {
                    // Otherwise unwrap the resolved value or use the type default
                    convert(quote! { partial.#key.unwrap_or_default() })
                }
            }
        } else {
            let segment = if self.args.flatten || self.serde_args.flatten {
                String::new()
            } else {
                key_quoted
            };
            let mut value = self.value_type.get_from_partial_value(&segment);

            if self.args.partial_via.is_some() {
                value = quote! { Into::into(#value) };
            }

            if self.value_type.is_outer_boxed() {
                value = quote! { Box::new(#value) };
            }

            if self.is_nullable() {
                quote! {
                    if let Some(data) = partial.#key {
                        Some(#value)
                    } else {
                        None
                    }
                }
            } else if self.is_nested() {
                quote! {
                    {
                        let data = partial.#key;
                        #value
                    }
                }
            } else {
                quote! {
                    {
                        let data = partial.#key.unwrap_or_default();
                        #value
                    }
                }
            }
        }
    }

    pub fn generate_merge_statement(&self) -> TokenStream {
        self.value_type
            .get_merge_statement(&self.get_field_key(), &self.args)
    }

    /// Generate the expression that unwraps a required field or returns a
    /// missing-field error.
    ///
    /// References `__required_set` and `__required_together` declared by the
    /// struct's `from_partial` prelude (see
    /// [`Self::generate_required_set_statement`]) so the error can name any
    /// sibling required fields present in the partial.
    fn generate_required_value(key: &TokenStream, key_quoted: &str) -> TokenStream {
        quote! {
            partial.#key.ok_or_else(|| schematic::ConfigError::missing_required(
                &fields,
                #key_quoted,
                &__required_set,
                __required_together,
            ))?
        }
    }

    /// Return this field's path segment if `from_partial` fails when it is
    /// unset.
    pub fn required_segment(&self) -> Option<String> {
        // An outer-boxed field without `partial_via` stores its value directly
        // in the partial and is not checked for absence.
        let unchecked = self.value_type.is_outer_boxed() && self.args.partial_via.is_none();
        let required = matches!(self.value_type, FieldValue::Value { .. })
            && !self.is_nullable()
            && !unchecked
            && self.is_required();

        required.then(|| self.get_path_segment())
    }

    /// Generate a statement that records this field in `__required_set` when it
    /// is required and present in the partial.
    pub fn generate_required_set_statement(&self) -> Option<TokenStream> {
        let segment = self.required_segment()?;
        let key = self.get_field_key();

        Some(quote! {
            if partial.#key.is_some() {
                __required_set.push(#segment);
            }
        })
    }

    fn get_field_key(&self) -> TokenStream {
        self.name.as_ref().map_or_else(
            || {
                let index = Index(self.index);

                quote! { #index }
            },
            |name| quote! { #name },
        )
    }

    fn get_path_segment(&self) -> String {
        if self.name.is_some() {
            self.get_name(Some(&self.casing_format))
        } else {
            self.index.to_string()
        }
    }
}

struct Index(usize);

impl ToTokens for Index {
    fn to_tokens(&self, tokens: &mut TokenStream) {
        tokens.append(Literal::usize_unsuffixed(self.0));
    }
}
