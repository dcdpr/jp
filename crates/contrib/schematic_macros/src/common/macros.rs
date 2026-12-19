use darling::{FromDeriveInput, FromMeta, ast::NestedMeta};
use proc_macro2::{Ident, TokenStream};
use quote::{ToTokens, quote};
use syn::{Attribute, Data, DeriveInput, ExprPath, Fields, Generics};

use crate::{
    common::{Container, Field, SerdeMeta, TaggedFormat, Variant},
    utils::extract_common_attrs,
};

// #[serde()]
#[derive(FromDeriveInput, Default)]
#[darling(default, allow_unknown_fields, attributes(serde))]
pub struct ContainerSerdeArgs {
    pub default: bool,
    pub deny_unknown_fields: bool,

    // struct
    pub rename: Option<String>,
    pub rename_all: Option<String>,
    pub rename_all_fields: Option<String>,

    // enum
    pub content: Option<String>,
    pub expecting: Option<String>,
    pub tag: Option<String>,
    pub untagged: bool,
}

// #[config()], #[schematic()]
#[derive(FromDeriveInput, Default)]
#[darling(
    default,
    attributes(config, schematic),
    supports(struct_named, enum_any)
)]
pub struct MacroArgs {
    // config
    pub context: Option<ExprPath>,
    pub partial: PartialAttr,
    #[cfg(feature = "env")]
    pub env_prefix: Option<String>,
    pub is_empty: Option<ExprPath>,
    pub default: bool,

    // serde
    pub rename: Option<String>,
    pub rename_all: Option<String>,
    pub rename_all_fields: Option<String>,
    pub serde: SerdeMeta,
    pub no_deserialize_derive: bool,

    // Declare input shapes the derive cannot infer, for a type whose
    // `Deserialize` accepts more than its fields describe (a struct that also
    // deserializes from a bool, say).
    //
    // Names a `fn(&mut SchemaBuilder) -> Vec<Schema>`. The derived struct schema
    // is unioned with the returned variants, so field names and doc comments
    // are still described alongside the extra shapes.
    pub schema_union_with: Option<ExprPath>,

    // Say in the schema that the struct rejects input keys it has no field
    // for. The derived `Deserialize` still ignores them: the schema is what
    // tells a loader which keys were unknown, and this tells it the struct
    // wants them refused.
    pub schema_deny_unknown_fields: bool,

    // Quick hack to avoid `is_untagged` to generate a custom Deserialize impl,
    // which ignores any custom serde tags on an enum.
    pub skip_custom_untagged_enum_deserialize_impl: bool,
}

#[derive(Default, Debug)]
pub struct PartialAttr {
    meta: Vec<NestedMeta>,
}

impl ToTokens for PartialAttr {
    fn to_tokens(&self, tokens: &mut TokenStream) {
        let attrs: Vec<_> = self
            .meta
            .iter()
            .map(quote::ToTokens::to_token_stream)
            .collect();
        if !attrs.is_empty() {
            tokens.extend(quote! {#[#(#attrs),*]});
        }
    }
}

impl FromMeta for PartialAttr {
    fn from_list(items: &[NestedMeta]) -> darling::Result<Self> {
        Ok(Self {
            meta: items.to_vec(),
        })
    }
}

pub struct Macro<'l> {
    pub args: MacroArgs,
    pub serde_args: ContainerSerdeArgs,
    pub attrs: Vec<&'l Attribute>,
    pub casing_format: String,
    pub name: &'l Ident,
    pub generics: &'l Generics,
    pub type_of: Container<'l>,
}

impl<'l> Macro<'l> {
    pub fn from(input: &'l DeriveInput) -> Self {
        let args = MacroArgs::from_derive_input(input).unwrap_or_default();
        let serde_args = ContainerSerdeArgs::from_derive_input(input).unwrap_or_default();

        let base_casing_format = args
            .rename_all
            .as_deref()
            .or(serde_args.rename_all.as_deref());

        #[allow(unused_assignments)]
        let mut casing_format = String::new();

        let config_type = match &input.data {
            Data::Struct(data) => {
                base_casing_format
                    .unwrap_or("camelCase")
                    .clone_into(&mut casing_format);
                build_struct_container(&data.fields, &args, &serde_args, &casing_format)
            }
            Data::Enum(data) => {
                args.rename_all_fields
                    .as_deref()
                    .or(serde_args.rename_all_fields.as_deref())
                    .or(base_casing_format)
                    .unwrap_or("kebab-case")
                    .clone_into(&mut casing_format);
                build_enum_container(data, &args, &serde_args, &casing_format)
            }
            Data::Union(_) => {
                panic!("Unions are not supported.");
            }
        };

        Self {
            args,
            serde_args,
            attrs: extract_common_attrs(&input.attrs),
            name: &input.ident,
            generics: &input.generics,
            type_of: config_type,
            casing_format,
        }
    }

    #[cfg(feature = "schema")]
    pub fn get_name(&self) -> String {
        match &self.args.rename {
            Some(local) => local.to_owned(),
            _ => {
                if let Some(serde) = &self.serde_args.rename {
                    serde.to_owned()
                } else {
                    self.name.to_string()
                }
            }
        }
    }

    /// Whether the type's schema says it rejects input keys it has no field
    /// for.
    ///
    /// `#[config(schema_deny_unknown_fields)]` says so in the schema alone, for
    /// a loader that reads the schema to act on.
    /// `#[serde(deny_unknown_fields)]` also makes the derived `Deserialize`
    /// reject them.
    pub fn schema_denies_unknown_fields(&self) -> bool {
        self.args.schema_deny_unknown_fields || self.serde_args.deny_unknown_fields
    }

    pub fn get_serde_meta(&self) -> TokenStream {
        let mut meta = vec![];

        match &self.type_of {
            Container::NamedStruct { .. } => {
                meta.push(quote! { default });

                if self.serde_args.deny_unknown_fields {
                    meta.push(quote! { deny_unknown_fields });
                }
            }
            Container::UnnamedStruct { .. } => {
                meta.push(quote! { default });
            }
            Container::Enum { .. } => {
                match &self.args.serde.content {
                    Some(content) => {
                        meta.push(quote! { content = #content });
                    }
                    _ => {
                        if let Some(content) = &self.serde_args.content {
                            meta.push(quote! { content = #content });
                        }
                    }
                }

                match &self.args.serde.tag {
                    Some(tag) => {
                        meta.push(quote! { tag = #tag });
                    }
                    _ => {
                        if let Some(tag) = &self.serde_args.tag {
                            meta.push(quote! { tag = #tag });
                        }
                    }
                }

                if self.args.serde.untagged || self.serde_args.untagged {
                    meta.push(quote! { untagged });
                }
            }
        }

        match &self.args.serde.expecting {
            Some(expecting) => {
                meta.push(quote! { expecting = #expecting });
            }
            _ => {
                if let Some(expecting) = &self.serde_args.expecting {
                    meta.push(quote! { expecting = #expecting });
                }
            }
        }

        match &self.args.rename {
            Some(rename) => {
                meta.push(quote! { rename = #rename });
            }
            _ => {
                if let Some(rename) = &self.serde_args.rename {
                    meta.push(quote! { rename = #rename });
                }
            }
        }

        let rename_all = &self.casing_format;

        meta.push(quote! { rename_all = #rename_all });

        quote! {
            #(#meta),*
        }
    }

    pub fn get_partial_attrs(&self) -> Vec<TokenStream> {
        let serde_meta = self.get_serde_meta();
        let mut attrs = vec![quote! { #[serde(#serde_meta) ]}];

        for attr in &self.attrs {
            attrs.push(quote! { #attr });
        }
        let partial = &self.args.partial;
        attrs.push(quote! { #partial });

        attrs
    }

    pub fn is_untagged(&self) -> bool {
        (self.args.serde.untagged || self.serde_args.untagged)
            && !self.args.skip_custom_untagged_enum_deserialize_impl
    }
}

fn build_struct_container<'l>(
    fields: &'l Fields,
    args: &MacroArgs,
    serde_args: &ContainerSerdeArgs,
    casing_format: &str,
) -> Container<'l> {
    let build_field = |index: usize, raw_field: &'l syn::Field| {
        let mut field = Field::from(raw_field);
        field.index = index;
        field.serde_args.inherit_from_container(serde_args);
        casing_format.clone_into(&mut field.casing_format);
        #[cfg(feature = "env")]
        field.env_prefix.clone_from(&args.env_prefix);
        #[cfg(not(feature = "env"))]
        let _ = args;
        field
    };

    match fields {
        Fields::Named(fields) => Container::NamedStruct {
            fields: fields
                .named
                .iter()
                .enumerate()
                .map(|(index, f)| build_field(index, f))
                .collect(),
        },
        Fields::Unnamed(fields) => Container::UnnamedStruct {
            fields: fields
                .unnamed
                .iter()
                .enumerate()
                .map(|(index, f)| build_field(index, f))
                .collect(),
        },
        Fields::Unit => {
            panic!("Unit structs are not supported.");
        }
    }
}

fn build_enum_container<'l>(
    data: &'l syn::DataEnum,
    args: &MacroArgs,
    serde_args: &ContainerSerdeArgs,
    casing_format: &str,
) -> Container<'l> {
    let tagged_format = if args.serde.untagged || serde_args.untagged {
        TaggedFormat::Untagged
    } else {
        match (
            args.serde.tag.as_ref().or(serde_args.tag.as_ref()),
            args.serde.content.as_ref().or(serde_args.content.as_ref()),
        ) {
            (Some(tag), Some(content)) => {
                TaggedFormat::Adjacent(tag.to_owned(), content.to_owned())
            }
            (Some(tag), None) => TaggedFormat::Internal(tag.to_owned()),
            _ => TaggedFormat::External,
        }
    };

    Container::Enum {
        variants: data
            .variants
            .iter()
            .map(|variant| {
                assert!(
                    !matches!(variant.fields, Fields::Named(_)),
                    "Named enum variants are not supported."
                );

                let mut field = Variant::from(variant);
                casing_format.clone_into(&mut field.casing_format);
                field.tagged_format.clone_from(&tagged_format);
                field
            })
            .collect(),
    }
}
