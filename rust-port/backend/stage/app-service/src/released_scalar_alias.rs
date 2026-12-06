//! One direct ordinary scalar type alias for canonical optional Rust symbol.
//! Consumes only the already admitted AST on its joined parser worker. No type
//! resolution, macro expansion, project/index, path or output source access.
use syn::{ItemType, Type, Visibility, spanned::Spanned, visit::Visit};

pub(super) fn scalar_spelling(name: &str) -> bool {
    matches!(
        name,
        "bool"
            | "char"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "f32"
            | "f64"
    )
}

struct LocalBoundary<'a> {
    query: &'a str,
    scalar: &'a str,
    opaque: bool,
}

impl<'ast> Visit<'ast> for LocalBoundary<'_> {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        // Refuse a visible same-spelled local type declaration rather than
        // implying that the scalar spelling refers to the standard type.
        let declaration = match item {
            syn::Item::Type(value) => Some(&value.ident),
            syn::Item::Struct(value) => Some(&value.ident),
            syn::Item::Enum(value) => Some(&value.ident),
            syn::Item::Union(value) => Some(&value.ident),
            syn::Item::Trait(value) => Some(&value.ident),
            syn::Item::TraitAlias(value) => Some(&value.ident),
            _ => None,
        };
        if declaration.is_some_and(|name| name == self.scalar) {
            self.opaque = true;
        }
        syn::visit::visit_item(self, item);
    }
    fn visit_item_use(&mut self, _: &'ast syn::ItemUse) {
        self.opaque = true;
    }
    fn visit_item_extern_crate(&mut self, _: &'ast syn::ItemExternCrate) {
        self.opaque = true;
    }
    fn visit_item_mod(&mut self, _: &'ast syn::ItemMod) {
        self.opaque = true;
    }
    fn visit_attribute(&mut self, _: &'ast syn::Attribute) {
        self.opaque = true;
    }
    fn visit_macro(&mut self, _: &'ast syn::Macro) {
        self.opaque = true;
    }
    fn visit_token_stream(&mut self, _: &'ast proc_macro2::TokenStream) {
        // No unfinished dialect over unparsed/verbatim constructs.
        self.opaque = true;
    }
    fn visit_trait_item_type(&mut self, item: &'ast syn::TraitItemType) {
        // The ordinary declaration projector omits members with no default.
        // Do not confuse such a name with the direct requested alias.
        if item.ident == self.query {
            self.opaque = true;
        }
        syn::visit::visit_trait_item_type(self, item);
    }
}

pub(super) fn admits(file: &syn::File, alias: &ItemType, query: &str, source: &str) -> bool {
    matches!(alias.vis, Visibility::Inherited | Visibility::Public(_))
        && admits_shape(file, alias, query, source)
}

// Only the scoped ordinary local symbol route calls this stricter variant.
// Keep restricted visibility out of the established shared alias admission.
pub(super) fn admits_local_crate(
    file: &syn::File,
    alias: &ItemType,
    query: &str,
    source: &str,
) -> bool {
    let Visibility::Restricted(visibility) = &alias.vis else {
        return false;
    };
    file.items.len() == 1
        && visibility.in_token.is_none()
        && visibility.path.is_ident("crate")
        && source.get(visibility.span().byte_range()) == Some("pub(crate)")
        && admits_shape(file, alias, query, source)
}

fn admits_shape(file: &syn::File, alias: &ItemType, query: &str, source: &str) -> bool {
    if source.get(alias.ident.span().byte_range()) != Some(query)
        || scalar_spelling(query)
        || alias.modifiers.require_empty().is_err()
        || alias.generics.lt_token.is_some()
        || !alias.generics.params.is_empty()
        || alias.generics.where_clause.is_some()
        || file.shebang.is_some()
    {
        return false;
    }
    let Type::Path(rhs) = alias.ty.as_ref() else {
        return false;
    };
    if rhs.qself.is_some()
        || rhs.path.leading_colon.is_some()
        || rhs.path.segments.len() != 1
        || !rhs.attrs.is_empty()
    {
        return false;
    }
    let Some(segment) = rhs.path.segments.first() else {
        return false;
    };
    if !segment.arguments.is_empty() {
        return false;
    }
    let Some(scalar) = source
        .get(segment.ident.span().byte_range())
        .filter(|name| scalar_spelling(name))
    else {
        return false;
    };
    // Never name imported, external or macro-expanded types. The accepted
    // scalar spelling is a lexical admission, not a claim about binding.
    let mut boundary = LocalBoundary {
        query,
        scalar,
        opaque: false,
    };
    boundary.visit_file(file);
    !boundary.opaque
}
