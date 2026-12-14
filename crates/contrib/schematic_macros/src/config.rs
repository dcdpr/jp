pub mod container;
pub mod field;
pub mod field_value;
pub mod variant;

use proc_macro2::TokenStream;
use quote::{ToTokens, format_ident, quote};
use syn::{Generics, parse_quote};

use crate::{common::Macro, utils::instrument_quote};

pub struct ConfigMacro<'l>(pub Macro<'l>);

/// Extend `generics` with predicates from `predicate_factory` applied to every
/// type parameter of `base_generics`, then return the cloned `Generics`.
fn extend_with_predicates<F>(base_generics: &Generics, predicate_factory: F) -> Generics
where
    F: Fn(&syn::Ident) -> syn::WherePredicate,
{
    let mut generics = base_generics.clone();
    let wc = generics.make_where_clause();
    for tp in base_generics.type_params() {
        wc.predicates.push(predicate_factory(&tp.ident));
    }
    generics
}

impl ToTokens for ConfigMacro<'_> {
    fn to_tokens(&self, tokens: &mut TokenStream) {
        let cfg = &self.0;
        let name = cfg.name;

        let serde = quote! { ::schematic::serde };

        let generics = extend_with_predicates(
            cfg.generics,
            |ident| parse_quote!(#ident: Clone + std::fmt::Debug + PartialEq + #serde::Serialize + #serde::de::DeserializeOwned),
        );
        let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();

        let schematic_generics = extend_with_predicates(
            cfg.generics,
            |ident| parse_quote!(#ident: schematic::Schematic),
        );
        let schematic_where = schematic_generics.where_clause.as_ref();

        let partial_schematic_generics = extend_with_predicates(
            cfg.generics,
            |ident| parse_quote!(#ident: Clone + PartialEq + #serde::Serialize + #serde::de::DeserializeOwned + schematic::Schematic),
        );
        let partial_schematic_where = partial_schematic_generics.where_clause.as_ref();

        let partial_config_generics = extend_with_predicates(
            cfg.generics,
            |ident| parse_quote!(#ident: Clone + PartialEq + #serde::Serialize + #serde::de::DeserializeOwned + schematic::Schematic),
        );
        let partial_config_where = partial_config_generics.where_clause.as_ref();

        // Generate the partial implementation
        let partial_name = format_ident!("Partial{}", cfg.name);
        let partial_attrs = cfg.get_partial_attrs();
        let is_untagged = cfg.is_untagged();
        let partial = cfg.type_of.generate_partial(
            &partial_name,
            &partial_attrs,
            cfg.generics,
            !cfg.args.no_deserialize_derive,
            is_untagged,
        );
        let partial_default_impl = cfg.type_of.generate_partial_default_impl(
            &partial_name,
            cfg.generics,
            !cfg.args.no_deserialize_derive,
            is_untagged,
        );

        tokens.extend(quote! {
            #partial
            #partial_default_impl
        });

        let instrument = instrument_quote();
        tokens.extend(emit_config_impls(&ConfigImplArgs {
            cfg,
            name,
            partial_name: &partial_name,
            impl_generics: &impl_generics,
            ty_generics: &ty_generics,
            partial_config_where,
            instrument: &instrument,
        }));

        if cfg.args.default {
            tokens.extend(emit_default_impl(
                name,
                &impl_generics,
                &ty_generics,
                where_clause,
                &instrument,
            ));
        }

        #[cfg(feature = "schema")]
        tokens.extend(emit_schematic_impls(&SchematicImplArgs {
            cfg,
            name,
            partial_name: &partial_name,
            impl_generics: &impl_generics,
            ty_generics: &ty_generics,
            schematic_where,
            partial_schematic_where,
            instrument: &instrument,
        }));

        #[cfg(not(feature = "schema"))]
        tokens.extend(emit_minimal_schematic_impls(
            name,
            &partial_name,
            &impl_generics,
            &ty_generics,
            where_clause,
        ));
    }
}

#[cfg(feature = "schema")]
struct SchematicImplArgs<'a> {
    cfg: &'a Macro<'a>,
    name: &'a syn::Ident,
    partial_name: &'a syn::Ident,
    impl_generics: &'a syn::ImplGenerics<'a>,
    ty_generics: &'a syn::TypeGenerics<'a>,
    schematic_where: Option<&'a syn::WhereClause>,
    partial_schematic_where: Option<&'a syn::WhereClause>,
    instrument: &'a TokenStream,
}

/// The body of a `schema_name` that says which instantiation it describes.
///
/// A schema names each type it expands and refers back to that name wherever
/// the type appears again, so a name has to identify one type.
/// A generic named after its base alone does not: `MergeableMap<ToolConfig>`
/// and `MergeableMap<ToolParameterConfig>` would both answer `MergeableMap`,
/// and a consumer resolving a reference by name would walk a value against
/// whichever of them it met first.
///
/// The arguments are appended instead, so the two are `MergeableMap_ToolConfig`
/// and `MergeableMap_ToolParameterConfig`.
/// An argument with no name of its own (a primitive) contributes nothing, which
/// leaves the base name for a type generic only over those.
#[cfg(feature = "schema")]
fn generate_schema_name(base: &str, generics: &syn::Generics) -> TokenStream {
    let type_params = generics.type_params().map(|param| &param.ident);
    let mut appends = type_params.peekable();

    if appends.peek().is_none() {
        return quote! { Some(#base.into()) };
    }

    let appends = appends.map(|ident| {
        quote! {
            if let Some(argument) = <#ident as schematic::Schematic>::schema_name() {
                name.push('_');
                name.push_str(&argument);
            }
        }
    });

    quote! {
        let mut name = String::from(#base);
        #(#appends)*
        Some(name)
    }
}

#[cfg(feature = "schema")]
fn emit_schematic_impls(args: &SchematicImplArgs<'_>) -> TokenStream {
    let &SchematicImplArgs {
        cfg,
        name,
        partial_name,
        impl_generics,
        ty_generics,
        schematic_where,
        partial_schematic_where,
        instrument,
    } = args;

    let schema_name = cfg.get_name();
    let schema_impl = cfg
        .type_of
        .generate_schema(&cfg.attrs, cfg.schema_denies_unknown_fields());
    let partial_schema_name = partial_name.to_string();
    let partial_schema_impl = crate::common::Container::generate_partial_schema(name, cfg.generics);

    let schema_name_impl = generate_schema_name(&schema_name, cfg.generics);
    let partial_schema_name_impl = generate_schema_name(&partial_schema_name, cfg.generics);

    // `schema_union_with` unions the derived schema with caller-supplied
    // variants, for a type that deserializes from more shapes than its fields
    // describe. Using it asserts the extra shapes are shorthands for the fields,
    // which is what lets the union name an expanded form below. The partial's
    // impl delegates here, so it sees the union too.
    let build_body = match cfg.args.schema_union_with.as_ref() {
        None => quote! {
            #schema_impl
        },
        Some(path) => quote! {
            let described = { #schema_impl };
            let mut variants = #path(&mut schema);

            // The derived schema goes last and is marked as the expanded form:
            // the caller-supplied variants are shorthand spellings of it, so a
            // consumer resolving keys should follow the derived fields.
            let expanded = variants.len();
            variants.push(described);

            schema.union(UnionType::new_any(variants).with_expanded_index(expanded))
        },
    };

    quote! {
        #[automatically_derived]
        impl #impl_generics schematic::Schematic for #name #ty_generics #schematic_where {
            fn schema_name() -> Option<String> {
                #schema_name_impl
            }

            #instrument
            fn build_schema(mut schema: schematic::SchemaBuilder) -> schematic::Schema {
                use schematic::schema::*;

                #build_body
            }
        }

        #[automatically_derived]
        impl #impl_generics schematic::Schematic for #partial_name #ty_generics #partial_schematic_where {
            fn schema_name() -> Option<String> {
                #partial_schema_name_impl
            }

            #instrument
            fn build_schema(mut schema: schematic::SchemaBuilder) -> schematic::Schema {
                #partial_schema_impl
                schema
            }
        }
    }
}

#[cfg(not(feature = "schema"))]
fn emit_minimal_schematic_impls(
    name: &syn::Ident,
    partial_name: &syn::Ident,
    impl_generics: &syn::ImplGenerics<'_>,
    ty_generics: &syn::TypeGenerics<'_>,
    where_clause: Option<&syn::WhereClause>,
) -> TokenStream {
    quote! {
        #[automatically_derived]
        impl #impl_generics schematic::Schematic for #name #ty_generics #where_clause {}

        #[automatically_derived]
        impl #impl_generics schematic::Schematic for #partial_name #ty_generics #where_clause {}
    }
}

struct ConfigImplArgs<'a> {
    cfg: &'a Macro<'a>,
    name: &'a syn::Ident,
    partial_name: &'a syn::Ident,
    impl_generics: &'a syn::ImplGenerics<'a>,
    ty_generics: &'a syn::TypeGenerics<'a>,
    partial_config_where: Option<&'a syn::WhereClause>,
    instrument: &'a TokenStream,
}

fn emit_config_impls(args: &ConfigImplArgs<'_>) -> TokenStream {
    let &ConfigImplArgs {
        cfg,
        name,
        partial_name,
        impl_generics,
        ty_generics,
        partial_config_where,
        instrument,
    } = args;

    let default_values = cfg.type_of.generate_default_values();
    let empty_values = cfg.type_of.generate_empty_values();
    let finalize = cfg.type_of.generate_finalize();
    let merge = cfg.type_of.generate_merge();
    let from_partial = cfg.type_of.generate_from_partial(partial_name);
    let settings_metadata = cfg.type_of.generate_settings_metadata();

    let is_empty_impl = if let Some(func) = &cfg.args.is_empty {
        quote! { #func(self) }
    } else {
        cfg.type_of.generate_is_empty_impl()
    };

    let context = if let Some(ctx) = cfg.args.context.as_ref() {
        quote! { #ctx }
    } else {
        quote! { () }
    };

    let env_method = if cfg!(feature = "env") {
        let env_values = cfg.type_of.generate_env_values();

        quote! {
            #instrument
            fn env_values() -> std::result::Result<Option<Self>, schematic::ConfigError> {
                use schematic::internal::*;
                #env_values
            }
        }
    } else {
        quote! {}
    };

    quote! {
        #[automatically_derived]
        impl #impl_generics schematic::PartialConfig for #partial_name #ty_generics #partial_config_where {
            type Context = #context;

            #instrument
            fn empty() -> Self {
                #empty_values
            }

            fn is_empty(&self) -> bool {
                #is_empty_impl
            }

            #instrument
            fn default_values(context: &Self::Context) -> std::result::Result<Option<Self>, schematic::ConfigError> {
                use schematic::internal::*;
                #default_values
            }

            #env_method

            #instrument
            fn finalize(self, context: &Self::Context) -> std::result::Result<Self, schematic::ConfigError> {
                #finalize
            }

            #instrument
            fn merge(
                &mut self,
                context: &Self::Context,
                mut next: Self,
            ) -> std::result::Result<(), schematic::ConfigError> {
                use schematic::internal::*;
                #merge
            }
        }

        #[automatically_derived]
        impl #impl_generics schematic::Config for #name #ty_generics #partial_config_where {
            type Partial = #partial_name #ty_generics;

            #instrument
            fn from_partial(partial: Self::Partial, fields: Vec<String>) -> std::result::Result<Self, schematic::ConfigError> {
                #from_partial
            }

            #instrument
            fn settings() -> schematic::ConfigSettingMap {
                #settings_metadata
            }
        }
    }
}

fn emit_default_impl(
    name: &syn::Ident,
    impl_generics: &syn::ImplGenerics<'_>,
    ty_generics: &syn::TypeGenerics<'_>,
    where_clause: Option<&syn::WhereClause>,
    instrument: &TokenStream,
) -> TokenStream {
    quote! {
        #[automatically_derived]
        impl #impl_generics Default for #name #ty_generics #where_clause {
            #instrument
            fn default() -> Self {
                let context = <<Self as schematic::Config>::Partial as schematic::PartialConfig>::Context::default();

                let defaults = <<Self as schematic::Config>::Partial as schematic::PartialConfig>::default_values(&context).unwrap().unwrap_or_default();

                <Self as schematic::Config>::from_partial(defaults, vec![])
                    .expect("any partial with missing required values will not derive Default")
            }
        }
    }
}
