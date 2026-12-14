use proc_macro2::TokenStream;
use quote::{ToTokens, quote};

use crate::{
    common::{Field, Variant},
    utils::expr_path_with_turbofish,
};

pub enum Container<'l> {
    NamedStruct { fields: Vec<Field<'l>> },
    UnnamedStruct { fields: Vec<Field<'l>> },
    Enum { variants: Vec<Variant<'l>> },
}

impl Container<'_> {
    pub fn has_nested(&self) -> bool {
        match self {
            Self::NamedStruct { fields } | Self::UnnamedStruct { fields } => {
                fields.iter().any(super::field::Field::is_nested)
            }
            Self::Enum { variants } => variants.iter().any(super::variant::Variant::is_nested),
        }
    }

    pub fn generate_settings_metadata(&self) -> TokenStream {
        let mut settings = vec![];

        let format_alias = |ts: TokenStream| {
            format!("{ts}")
                .replace(" < ", "<")
                .replace("< ", "<")
                .replace(" <", "<")
                .replace(" > ", ">")
                .replace("> ", ">")
                .replace(" >", ">")
        };

        match self {
            Self::NamedStruct { fields } | Self::UnnamedStruct { fields } => {
                for field in fields {
                    let name = if field.name.is_some() {
                        field.get_name(Some(&field.casing_format))
                    } else {
                        field.index.to_string()
                    };
                    let env_key = if let Some(value) = field.get_env_var() {
                        quote!(Some(#value.into()))
                    } else {
                        quote!(None)
                    };
                    let nested = if field.is_nested() {
                        let value = field.value_type.get_config_type();
                        let value = expr_path_with_turbofish(value);

                        quote!(Some(#value::settings()))
                    } else {
                        quote!(None)
                    };
                    let type_alias = format_alias(field.value.to_token_stream());

                    settings.push(quote! {
                        (#name.into(), schematic::ConfigSetting {
                            env_key: #env_key,
                            nested: #nested,
                            type_alias: #type_alias.into(),
                        }),
                    });
                }
            }
            Self::Enum { variants } => {
                for variant in variants {
                    let name = variant.get_name(Some(&variant.casing_format));
                    let type_alias = format_alias(variant.value.to_token_stream());

                    settings.push(quote! {
                        (#name.into(), schematic::ConfigSetting {
                            type_alias: #type_alias.into(),
                            ..Default::default()
                        }),
                    });
                }
            }
        }

        quote! {
            std::collections::BTreeMap::from_iter([
                #(#settings)*
            ])
        }
    }

    /// Generate the body of `Schematic::build_schema`.
    ///
    /// `deny_unknown_fields` is recorded on a named struct's schema, so a
    /// consumer walking a value against it knows the type rejects keys it has
    /// no field for.
    #[cfg(feature = "schema")]
    pub fn generate_schema(
        &self,
        attrs: &[&syn::Attribute],
        deny_unknown_fields: bool,
    ) -> TokenStream {
        use crate::utils::{extract_comment, extract_deprecated};

        let deprecated = if let Some(comment) = extract_deprecated(attrs) {
            quote! { schema.set_deprecated(#comment); }
        } else {
            quote! {}
        };
        let description = if let Some(comment) = extract_comment(attrs) {
            quote! { schema.set_description(#comment); }
        } else {
            quote! {}
        };

        match self {
            Self::NamedStruct { fields, .. } => {
                let schema_types = fields
                    .iter()
                    .filter_map(|f| {
                        if f.is_excluded() {
                            None
                        } else {
                            Some(f.generate_schema_type(true))
                        }
                    })
                    .collect::<Vec<_>>();

                if fields.is_empty() {
                    quote! {
                        #deprecated
                        #description
                        schema.structure(StructType {
                            deny_unknown_fields: #deny_unknown_fields,
                            ..StructType::default()
                        })
                    }
                } else {
                    quote! {
                        #deprecated
                        #description
                        schema.structure(StructType {
                            deny_unknown_fields: #deny_unknown_fields,
                            ..StructType::new([
                                #(#schema_types),*
                            ])
                        })
                    }
                }
            }
            Self::UnnamedStruct { fields, .. } => {
                let schema_types = fields
                    .iter()
                    .filter_map(|f| {
                        if f.is_excluded() {
                            None
                        } else {
                            Some(f.generate_schema_type(false))
                        }
                    })
                    .collect::<Vec<_>>();

                if fields.len() == 1 {
                    let single_type = &schema_types[0];

                    quote! {
                        let mut schema = #single_type;
                        #deprecated
                        #description
                        schema
                    }
                } else {
                    quote! {
                        #deprecated
                        #description
                        schema.tuple(TupleType::new([
                            #(#schema_types),*
                        ]))
                    }
                }
            }
            Self::Enum { variants } => generate_enum_schema(variants, &deprecated, &description),
        }
    }
}

#[cfg(feature = "schema")]
fn generate_enum_schema(
    variants: &[super::variant::Variant<'_>],
    deprecated: &TokenStream,
    description: &TokenStream,
) -> TokenStream {
    use syn::Fields;

    use crate::utils::map_option_argument_quote;

    let is_all_unit_enum = variants
        .iter()
        .all(|v| matches!(v.value.fields, Fields::Unit));
    let mut default_index = None;
    let mut expanded_index = None;
    let mut variants_types = Vec::with_capacity(variants.len());

    // Both indices address the emitted variant list, so they count emitted
    // variants rather than declared ones: an excluded variant ahead of them
    // would otherwise shift every later index by one.
    for variant in variants {
        if variant.is_excluded() {
            continue;
        }

        let index = variants_types.len();

        if variant.is_schema_default() {
            default_index = Some(index);
        }

        if variant.args.expanded {
            expanded_index = Some(index);
        }

        variants_types.push(variant.generate_schema_type(is_all_unit_enum));
    }

    let expanded = expanded_index.map_or_else(
        || quote! {},
        |index| quote! { union = union.with_expanded_index(#index); },
    );
    let default_index = map_option_argument_quote(default_index);

    if is_all_unit_enum {
        quote! {
            #deprecated
            #description
            schema.enumerable(EnumType::from_schemas(
                [
                    #(#variants_types),*
                ],
                #default_index,
            ))
        }
    } else {
        quote! {
            #deprecated
            #description

            let mut union = UnionType::from_schemas(
                [
                    #(#variants_types),*
                ],
                #default_index,
            );
            #expanded

            schema.union(union)
        }
    }
}
