//! The schema of an input, and reading what an AI filled in by it.

use agent_hub_client::{ProjectState, Role};
use anyhow::{Context as _, Result, bail};
use schemars::generate::SchemaSettings;
use schemars::transform::{Transform, transform_subschemas};
use schemars::{JsonSchema, Schema};
use serde::de::DeserializeOwned;
use serde_json::{Map, Number, Value};

/// What somebody in a plan is started for.
pub const PLAN_ROLES: [Role; 5] = [
    Role::BranchManager,
    Role::Writer,
    Role::Reviewer,
    Role::Tester,
    Role::Reader,
];

/// The possible values of what depends on the project. They only change when the
/// user saves or installs something: a schema that changes all the time would
/// cost the agents their prompt caches.
#[derive(Clone, Debug, Default)]
pub struct Choices {
    installed: Vec<String>,
    suited: Vec<String>,
    teams: Vec<String>,
}

impl Choices {
    pub fn of(project: &ProjectState) -> Self {
        let clis = |is_wanted: &dyn Fn(&[Role]) -> bool| {
            let clis = project.clis.iter().filter(|cli| is_wanted(&cli.roles));
            clis.map(|cli| cli.id.clone()).collect()
        };
        Self {
            installed: clis(&|_| true),
            suited: clis(&|roles| PLAN_ROLES.iter().any(|role| roles.contains(role))),
            teams: project.teams.iter().map(|team| team.name.clone()).collect(),
        }
    }

    /// For chats that can belong to different projects, which have different teams.
    pub fn everywhere(project: &ProjectState) -> Self {
        Self {
            teams: Vec::new(),
            ..Self::of(project)
        }
    }

    fn named(&self, name: &str) -> &[String] {
        match name {
            "installed" => &self.installed,
            "suited" => &self.suited,
            "teams" => &self.teams,
            _ => &[],
        }
    }
}

impl Transform for Choices {
    fn transform(&mut self, schema: &mut Schema) {
        if let Some(schema) = schema.as_object_mut() {
            // They cost tokens and say nothing that an AI could use.
            for noise in ["$schema", "title", "default", "format"] {
                schema.remove(noise);
            }
            // Leaving a value out is the one way to say that it is not set.
            if let Some(Value::Array(types)) = schema.get_mut("type") {
                types.retain(|kind| kind != "null");
                if let [kind] = types.as_slice() {
                    let kind = kind.clone();
                    schema.insert("type".into(), kind);
                }
            }
            if let Some(Value::String(name)) = schema.remove("choices") {
                let choices = self.named(&name);
                if !choices.is_empty() {
                    schema.insert("enum".into(), choices.into());
                }
            }
            if schema.remove("brief").is_some() {
                let inside = schema.iter_mut();
                let inside = inside.filter(|(name, _)| *name != "description");
                inside.for_each(|(_, value)| without_descriptions(value));
            }
        }
        transform_subschemas(self, schema);
    }
}

pub fn schema_of<T: JsonSchema>(choices: &Choices) -> Value {
    let mut settings = SchemaSettings::draft2020_12().for_deserialize();
    settings.inline_subschemas = true;
    let mut schema = settings
        .into_generator()
        .into_root_schema_for::<T>()
        .to_value();
    if let Ok(schema) = <&mut Schema>::try_from(&mut schema) {
        choices.clone().transform(schema);
    }
    schema
}

fn without_descriptions(schema: &mut Value) {
    match schema {
        Value::Object(fields) => {
            // A field of ours that is called so has a schema there, not text.
            if fields.get("description").is_some_and(Value::is_string) {
                fields.remove("description");
            }
            fields.values_mut().for_each(without_descriptions);
        }
        Value::Array(items) => items.iter_mut().for_each(without_descriptions),
        _ => {}
    }
}

/// Everything that is wrong with an input, and where.
#[derive(Debug, Default)]
pub struct Problems(Vec<String>);

impl Problems {
    /// `at`: such as `branches[1].steps[0].agent`.
    pub fn add(&mut self, at: &str, problem: impl std::fmt::Display) {
        self.0.push(format!("{at}: {problem}"));
    }

    /// Refuses the input if anything is wrong with it.
    pub fn check(self) -> Result<()> {
        if self.0.is_empty() {
            return Ok(());
        }
        bail!(
            "Nothing was done. Correct this and call the tool again:\n- {}",
            self.0.join("\n- ")
        )
    }
}

/// Reads `arguments` as `T`, without what can't be used, which goes to `problems`.
pub fn read<T: JsonSchema + DeserializeOwned>(
    arguments: Map<String, Value>,
    choices: &Choices,
    problems: &mut Problems,
) -> Result<T> {
    let schema = schema_of::<T>(choices);
    let fitted = Reader { problems }.object(&schema, arguments, "");
    serde_json::from_value(fitted).context("reading what the tool was called with")
}

struct Reader<'a> {
    problems: &'a mut Problems,
}

impl Reader<'_> {
    /// `value` as `schema` wants it. Small mistakes that can only mean one thing are
    /// put right, everything else is a problem.
    fn value(&mut self, schema: &Value, value: Value, at: &str) -> Option<Value> {
        let kind = match schema.get("type")? {
            Value::Array(types) if types.as_slice() == ["integer", "object"] => {
                if whole_number(&value).is_some() {
                    "integer"
                } else {
                    "object"
                }
            }
            kind => kind.as_str()?,
        };
        let value = match (kind, value) {
            // Some models write what is inside of a call as text.
            ("object" | "array", Value::String(text)) => match serde_json::from_str(&text) {
                Ok(inner @ (Value::Object(_) | Value::Array(_))) => inner,
                _ => Value::String(text),
            },
            (_, value) => value,
        };
        let expected = match (kind, value) {
            ("object", Value::Object(fields)) => return Some(self.object(schema, fields, at)),
            ("object", _) => "an object",
            ("array", Value::Array(items)) => return Some(self.list(schema, items, at)),
            ("array", item) => return Some(self.list(schema, vec![item], at)),
            ("string", Value::String(text)) => return self.text(schema, text, at),
            ("string", Value::Number(number)) => return self.text(schema, number.to_string(), at),
            ("string", _) => "text",
            ("integer", value) => match whole_number(&value) {
                Some(number) if number >= least(schema) => {
                    return Some(Value::Number(Number::from(number)));
                }
                Some(_) => {
                    let least = least(schema);
                    self.problems.add(at, format!("has to be at least {least}"));
                    return None;
                }
                None => "a whole number",
            },
            ("boolean", Value::Bool(value)) => return Some(Value::Bool(value)),
            ("boolean", Value::String(text)) if text.trim().eq_ignore_ascii_case("true") => {
                return Some(Value::Bool(true));
            }
            ("boolean", Value::String(text)) if text.trim().eq_ignore_ascii_case("false") => {
                return Some(Value::Bool(false));
            }
            ("boolean", _) => "true or false",
            _ => return None,
        };
        self.problems.add(at, format!("has to be {expected}"));
        None
    }

    fn object(&mut self, schema: &Value, fields: Map<String, Value>, at: &str) -> Value {
        let place = |name: &str| match at {
            "" => name.to_owned(),
            at => format!("{at}.{name}"),
        };
        let mut fields = fields
            .into_iter()
            .filter(|(_, value)| !is_unset(value))
            .collect::<Map<_, _>>();
        let required = schema.get("required").and_then(Value::as_array);
        let is_required = |name: &str| required.is_some_and(|it| it.iter().any(|it| it == name));
        let mut read = Map::new();
        let known = schema.get("properties").and_then(Value::as_object);
        for (name, schema) in known.into_iter().flatten() {
            match fields.remove(name) {
                Some(value) => {
                    if let Some(value) = self.value(schema, value, &place(name)) {
                        read.insert(name.clone(), value);
                    }
                }
                None if is_required(name) => self.problems.add(&place(name), "is missing"),
                None => {}
            }
        }
        let known = known.into_iter().flatten().map(|(name, _)| name.as_str());
        let known = known.collect::<Vec<_>>().join(", ");
        for name in fields.keys() {
            let is_beside = (at == "new" || at.ends_with(".new"))
                && matches!(name.as_str(), "model" | "effort");
            let problem = if is_beside {
                "does not exist here: model and effort go beside `name`".to_owned()
            } else {
                format!("does not exist. What can be set here: {known}")
            };
            self.problems.add(&place(name), problem);
        }
        Value::Object(read)
    }

    fn list(&mut self, schema: &Value, items: Vec<Value>, at: &str) -> Value {
        let schema = schema.get("items").unwrap_or(&Value::Null);
        let items = items.into_iter().enumerate();
        items
            .filter(|(_, item)| !is_unset(item))
            .filter_map(|(index, item)| self.value(schema, item, &format!("{at}[{index}]")))
            .collect()
    }

    fn text(&mut self, schema: &Value, text: String, at: &str) -> Option<Value> {
        let Some(choices) = schema.get("enum").and_then(Value::as_array) else {
            return Some(Value::String(text));
        };
        let choices = choices.iter().filter_map(Value::as_str).collect::<Vec<_>>();
        if let Some(choice) = choose(&choices, &text) {
            return Some(choice.into());
        }
        let problem = format!(
            "there is no \"{text}\". Choose from: {}",
            choices.join(", ")
        );
        self.problems.add(at, problem);
        None
    }
}

/// Whether a value says no more than leaving it out.
fn is_unset(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(text) => text.trim().is_empty(),
        Value::Array(items) => items.iter().all(is_unset),
        _ => false,
    }
}

fn whole_number(value: &Value) -> Option<u64> {
    match value {
        Value::Number(number) => number.as_u64().or_else(|| {
            let number = number.as_f64()?;
            (number >= 0.0 && number.fract() == 0.0).then_some(number as u64)
        }),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

fn least(schema: &Value) -> u64 {
    schema.get("minimum").and_then(Value::as_u64).unwrap_or(0)
}

/// Which of `choices` is meant, if that is beyond doubt: `needs changes` is
/// `needs_changes`.
pub fn choose<'a>(choices: &[&'a str], wanted: &str) -> Option<&'a str> {
    let letters = |word: &str| {
        let letters = word.chars().filter(|letter| letter.is_alphanumeric());
        letters.flat_map(char::to_lowercase).collect::<String>()
    };
    if let Some(choice) = choices.iter().find(|choice| **choice == wanted) {
        return Some(choice);
    }
    let wanted = letters(wanted);
    let mut similar = choices.iter().filter(|choice| letters(choice) == wanted);
    match (similar.next(), similar.next()) {
        (Some(choice), None) => Some(choice),
        _ => None,
    }
}
