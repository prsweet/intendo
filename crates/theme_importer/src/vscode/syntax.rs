use indexmap::IndexMap;
use serde::Deserialize;
use strum::EnumIter;

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum VsCodeTokenScope {
    One(String),
    Many(Vec<String>),
}

#[derive(Debug, Deserialize)]
pub struct VsCodeTokenColor {
    pub name: Option<String>,
    pub scope: Option<VsCodeTokenScope>,
    pub settings: VsCodeTokenColorSettings,
}

#[derive(Debug, Deserialize)]
pub struct VsCodeTokenColorSettings {
    pub foreground: Option<String>,
    pub background: Option<String>,
    #[serde(rename = "fontStyle")]
    pub font_style: Option<String>,
}

#[derive(Debug, PartialEq, Copy, Clone, EnumIter)]
pub enum IntendoSyntaxToken {
    Attribute,
    Boolean,
    Comment,
    CommentDoc,
    Constant,
    Constructor,
    Embedded,
    Emphasis,
    EmphasisStrong,
    Enum,
    Function,
    Hint,
    Keyword,
    Label,
    LinkText,
    LinkUri,
    Number,
    Operator,
    Predictive,
    Preproc,
    Primary,
    Property,
    Punctuation,
    PunctuationBracket,
    PunctuationDelimiter,
    PunctuationListMarker,
    PunctuationSpecial,
    String,
    StringEscape,
    StringRegex,
    StringSpecial,
    StringSpecialSymbol,
    Tag,
    TextLiteral,
    Title,
    Type,
    Variable,
    VariableSpecial,
    Variant,
}

impl std::fmt::Display for IntendoSyntaxToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}",
            match self {
                IntendoSyntaxToken::Attribute => "attribute",
                IntendoSyntaxToken::Boolean => "boolean",
                IntendoSyntaxToken::Comment => "comment",
                IntendoSyntaxToken::CommentDoc => "comment.doc",
                IntendoSyntaxToken::Constant => "constant",
                IntendoSyntaxToken::Constructor => "constructor",
                IntendoSyntaxToken::Embedded => "embedded",
                IntendoSyntaxToken::Emphasis => "emphasis",
                IntendoSyntaxToken::EmphasisStrong => "emphasis.strong",
                IntendoSyntaxToken::Enum => "enum",
                IntendoSyntaxToken::Function => "function",
                IntendoSyntaxToken::Hint => "hint",
                IntendoSyntaxToken::Keyword => "keyword",
                IntendoSyntaxToken::Label => "label",
                IntendoSyntaxToken::LinkText => "link_text",
                IntendoSyntaxToken::LinkUri => "link_uri",
                IntendoSyntaxToken::Number => "number",
                IntendoSyntaxToken::Operator => "operator",
                IntendoSyntaxToken::Predictive => "predictive",
                IntendoSyntaxToken::Preproc => "preproc",
                IntendoSyntaxToken::Primary => "primary",
                IntendoSyntaxToken::Property => "property",
                IntendoSyntaxToken::Punctuation => "punctuation",
                IntendoSyntaxToken::PunctuationBracket => "punctuation.bracket",
                IntendoSyntaxToken::PunctuationDelimiter => "punctuation.delimiter",
                IntendoSyntaxToken::PunctuationListMarker => "punctuation.list_marker",
                IntendoSyntaxToken::PunctuationSpecial => "punctuation.special",
                IntendoSyntaxToken::String => "string",
                IntendoSyntaxToken::StringEscape => "string.escape",
                IntendoSyntaxToken::StringRegex => "string.regex",
                IntendoSyntaxToken::StringSpecial => "string.special",
                IntendoSyntaxToken::StringSpecialSymbol => "string.special.symbol",
                IntendoSyntaxToken::Tag => "tag",
                IntendoSyntaxToken::TextLiteral => "text.literal",
                IntendoSyntaxToken::Title => "title",
                IntendoSyntaxToken::Type => "type",
                IntendoSyntaxToken::Variable => "variable",
                IntendoSyntaxToken::VariableSpecial => "variable.special",
                IntendoSyntaxToken::Variant => "variant",
            }
        )
    }
}

impl IntendoSyntaxToken {
    pub fn find_best_token_color_match<'a>(
        &self,
        token_colors: &'a [VsCodeTokenColor],
    ) -> Option<&'a VsCodeTokenColor> {
        let mut ranked_matches = IndexMap::new();

        for (ix, token_color) in token_colors.iter().enumerate() {
            if token_color.settings.foreground.is_none() {
                continue;
            }

            let Some(rank) = self.rank_match(token_color) else {
                continue;
            };

            if rank > 0 {
                ranked_matches.insert(ix, rank);
            }
        }

        ranked_matches
            .into_iter()
            .max_by_key(|(_, rank)| *rank)
            .map(|(ix, _)| &token_colors[ix])
    }

    fn rank_match(&self, token_color: &VsCodeTokenColor) -> Option<u32> {
        let candidate_scopes = match token_color.scope.as_ref()? {
            VsCodeTokenScope::One(scope) => vec![scope],
            VsCodeTokenScope::Many(scopes) => scopes.iter().collect(),
        }
        .iter()
        .flat_map(|scope| scope.split(',').map(|s| s.trim()))
        .collect::<Vec<_>>();

        let scopes_to_match = self.to_vscode();
        let number_of_scopes_to_match = scopes_to_match.len();

        let mut matches = 0;

        for (ix, scope) in scopes_to_match.into_iter().enumerate() {
            // Assign each entry a weight that is inversely proportional to its
            // position in the list.
            //
            // Entries towards the front are weighted higher than those towards the end.
            let weight = (number_of_scopes_to_match - ix) as u32;

            if candidate_scopes.contains(&scope) {
                matches += 1 + weight;
            }
        }

        Some(matches)
    }

    pub fn fallbacks(&self) -> &[Self] {
        match self {
            IntendoSyntaxToken::CommentDoc => &[IntendoSyntaxToken::Comment],
            IntendoSyntaxToken::Number => &[IntendoSyntaxToken::Constant],
            IntendoSyntaxToken::VariableSpecial => &[IntendoSyntaxToken::Variable],
            IntendoSyntaxToken::PunctuationBracket
            | IntendoSyntaxToken::PunctuationDelimiter
            | IntendoSyntaxToken::PunctuationListMarker
            | IntendoSyntaxToken::PunctuationSpecial => &[IntendoSyntaxToken::Punctuation],
            IntendoSyntaxToken::StringEscape
            | IntendoSyntaxToken::StringRegex
            | IntendoSyntaxToken::StringSpecial
            | IntendoSyntaxToken::StringSpecialSymbol => &[IntendoSyntaxToken::String],
            _ => &[],
        }
    }

    fn to_vscode(self) -> Vec<&'static str> {
        match self {
            IntendoSyntaxToken::Attribute => vec!["entity.other.attribute-name"],
            IntendoSyntaxToken::Boolean => vec!["constant.language"],
            IntendoSyntaxToken::Comment => vec!["comment"],
            IntendoSyntaxToken::CommentDoc => vec!["comment.block.documentation"],
            IntendoSyntaxToken::Constant => {
                vec!["constant", "constant.language", "constant.character"]
            }
            IntendoSyntaxToken::Constructor => {
                vec![
                    "entity.name.tag",
                    "entity.name.function.definition.special.constructor",
                ]
            }
            IntendoSyntaxToken::Embedded => vec!["meta.embedded"],
            IntendoSyntaxToken::Emphasis => vec!["markup.italic"],
            IntendoSyntaxToken::EmphasisStrong => vec![
                "markup.bold",
                "markup.italic markup.bold",
                "markup.bold markup.italic",
            ],
            IntendoSyntaxToken::Enum => vec!["support.type.enum"],
            IntendoSyntaxToken::Function => vec![
                "entity.function",
                "entity.name.function",
                "variable.function",
            ],
            IntendoSyntaxToken::Hint => vec![],
            IntendoSyntaxToken::Keyword => vec![
                "keyword",
                "keyword.other.fn.rust",
                "keyword.control",
                "keyword.control.fun",
                "keyword.control.class",
                "punctuation.accessor",
                "entity.name.tag",
            ],
            IntendoSyntaxToken::Label => vec![
                "label",
                "entity.name",
                "entity.name.import",
                "entity.name.package",
            ],
            IntendoSyntaxToken::LinkText => vec!["markup.underline.link", "string.other.link"],
            IntendoSyntaxToken::LinkUri => vec!["markup.underline.link", "string.other.link"],
            IntendoSyntaxToken::Number => vec!["constant.numeric", "number"],
            IntendoSyntaxToken::Operator => vec!["operator", "keyword.operator"],
            IntendoSyntaxToken::Predictive => vec![],
            IntendoSyntaxToken::Preproc => vec![
                "preproc",
                "meta.preprocessor",
                "punctuation.definition.preprocessor",
            ],
            IntendoSyntaxToken::Primary => vec![],
            IntendoSyntaxToken::Property => vec![
                "variable.member",
                "support.type.property-name",
                "variable.object.property",
                "variable.other.field",
            ],
            IntendoSyntaxToken::Punctuation => vec![
                "punctuation",
                "punctuation.section",
                "punctuation.accessor",
                "punctuation.separator",
                "punctuation.definition.tag",
            ],
            IntendoSyntaxToken::PunctuationBracket => vec![
                "punctuation.bracket",
                "punctuation.definition.tag.begin",
                "punctuation.definition.tag.end",
            ],
            IntendoSyntaxToken::PunctuationDelimiter => vec![
                "punctuation.delimiter",
                "punctuation.separator",
                "punctuation.terminator",
            ],
            IntendoSyntaxToken::PunctuationListMarker => {
                vec!["markup.list punctuation.definition.list.begin"]
            }
            IntendoSyntaxToken::PunctuationSpecial => vec!["punctuation.special"],
            IntendoSyntaxToken::String => vec!["string"],
            IntendoSyntaxToken::StringEscape => {
                vec!["string.escape", "constant.character", "constant.other"]
            }
            IntendoSyntaxToken::StringRegex => vec!["string.regex"],
            IntendoSyntaxToken::StringSpecial => vec!["string.special", "constant.other.symbol"],
            IntendoSyntaxToken::StringSpecialSymbol => {
                vec!["string.special.symbol", "constant.other.symbol"]
            }
            IntendoSyntaxToken::Tag => vec!["tag", "entity.name.tag", "meta.tag.sgml"],
            IntendoSyntaxToken::TextLiteral => vec!["text.literal", "string"],
            IntendoSyntaxToken::Title => vec!["title", "entity.name"],
            IntendoSyntaxToken::Type => vec![
                "entity.name.type",
                "entity.name.type.primitive",
                "entity.name.type.numeric",
                "keyword.type",
                "support.type",
                "support.type.primitive",
                "support.class",
            ],
            IntendoSyntaxToken::Variable => vec![
                "variable",
                "variable.language",
                "variable.member",
                "variable.parameter",
                "variable.parameter.function-call",
            ],
            IntendoSyntaxToken::VariableSpecial => vec![
                "variable.special",
                "variable.member",
                "variable.annotation",
                "variable.language",
            ],
            IntendoSyntaxToken::Variant => vec!["variant"],
        }
    }
}
