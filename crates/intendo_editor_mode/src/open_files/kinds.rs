use language::{Anchor, BufferSnapshot, Node, OutlineItem, ToOffset as _};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Kind {
    Function,
    Type,
    Value,
    Heading,
}

pub(super) fn classify(snapshot: &BufferSnapshot, row: &OutlineItem<Anchor>) -> Option<Kind> {
    let offsets = |range: &std::ops::Range<Anchor>| {
        (range.start.is_valid(snapshot) && range.end.is_valid(snapshot))
            .then(|| range.start.to_offset(snapshot)..range.end.to_offset(snapshot))
            .filter(|range| !range.is_empty())
    };
    let range = offsets(&row.range)?;
    let name = offsets(&row.selection_range)
        .filter(|name| range.start <= name.start && name.end <= range.end);
    let mut node = if let Some(name) = name.filter(|name| *name != range) {
        snapshot.syntax_ancestor(name)?
    } else {
        // Flat server symbols can use the whole declaration as the selection.
        // syntax_ancestor would skip an exact match and start outside the row.
        snapshot
            .syntax_layer_at(range.start)?
            .node()
            .named_descendant_for_byte_range(range.start, range.end)?
    };
    while range.start <= node.start_byte() && node.end_byte() <= range.end {
        if node.has_error() || node.is_missing() {
            return None;
        }
        if let Some(kind) = declaration_kind(node) {
            return Some(kind);
        }
        node = node.parent()?;
    }
    None
}

fn declaration_kind(node: Node<'_>) -> Option<Kind> {
    // A flat symbol can include the binding keyword. Multiple bindings are ambiguous.
    let node = if matches!(node.kind(), "lexical_declaration" | "variable_declaration")
        && let Some(binding) = node.named_child(0)
        && binding.kind() == "variable_declarator"
    {
        if node.named_child_count() != 1 {
            return None;
        }
        binding
    } else {
        node
    };
    let name = node.kind();
    if name == "declaration" || name == "field_declaration" || name.ends_with("_declarator") {
        let mut declarator = node;
        while let Some(child) = declarator.child_by_field_name("declarator") {
            if child.kind() == "function_declarator" {
                return Some(Kind::Function);
            }
            declarator = child;
        }
    }

    // Only strip declaration suffixes. A type_identifier or function_call is not a declaration.
    let stem = match name.rsplit_once('_') {
        Some((
            stem,
            "item" | "definition" | "declaration" | "declarator" | "specifier" | "spec"
            | "signature" | "elem",
        )) => stem,
        _ => name,
    };
    match stem {
        "function" | "function_signature" | "generator_function" | "method" | "abstract_method"
        | "constructor" => Some(Kind::Function),
        "class" | "abstract_class" | "struct" | "enum" | "interface" | "trait" | "type"
        | "type_alias" | "associated_type" | "union" | "impl" | "object" => Some(Kind::Type),
        "const" | "constant" | "static" | "variable" | "var" | "field" | "public_field" => {
            let mut value = node.child_by_field_name("value");
            while let Some(expression) = value {
                match expression.kind() {
                    "arrow_function"
                    | "function_expression"
                    | "generator_function"
                    | "function" => {
                        return Some(Kind::Function);
                    }
                    "parenthesized_expression" => value = expression.named_child(0),
                    _ => break,
                }
            }
            Some(Kind::Value)
        }
        "heading" | "atx_heading" | "setext_heading" => Some(Kind::Heading),
        _ => None,
    }
}
