use agent_hub_client::{OpenPoint, OpenPoints, PointId, WaitsFor};
use anyhow::{Context as _, Result};
use schemars::{JsonSchema, Schema};
use serde::Deserialize;
use serde_json::{Map, Value};

use super::ToolOutput;
use super::definitions::{Context, Input};
use super::schema::{Choices, Problems};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
#[schemars(transform = one_object)]
pub(super) enum Points {
    Add {
        /// One sentence.
        add: String,
        /// Who can close it. Default anybody.
        #[serde(default, rename = "for")]
        #[schemars(with = "String", extend("enum" = ["anybody", "user"]))]
        waits_for: WaitsFor,
    },
    Close {
        /// Point number.
        close: u64,
        /// How it ended.
        result: String,
        /// For a user point, quote the user's exact answer.
        users_words: Option<String>,
    },
    List {},
}

// Some CLIs require an object at the top. Keep the alternatives in the reader.
fn one_object(schema: &mut Schema) {
    let Some(Value::Array(forms)) = schema.remove("anyOf") else {
        return;
    };
    let mut fields = Map::new();
    for form in forms {
        if let Some(properties) = form.get("properties").and_then(Value::as_object) {
            fields.extend(properties.clone());
        }
    }
    *schema = schemars::json_schema!({
        "type": "object", "properties": fields, "additionalProperties": false
    });
}

impl Input for Points {
    const NEEDS_THE_PROJECT: bool = false;

    fn read(arguments: Map<String, Value>, _: &Choices, _: &mut Problems) -> Result<Self> {
        serde_json::from_value(Value::Object(arguments))
            .context("Give {}, add with optional for, or close with result.")
    }

    fn run(self, context: Context) -> Result<ToolOutput> {
        let action = match self {
            Self::List {} => OpenPoints::List,
            Self::Add { add, waits_for } => OpenPoints::Add {
                text: add,
                waits_for,
            },
            Self::Close {
                close,
                result,
                users_words,
            } => OpenPoints::Close {
                id: PointId(close),
                result,
                users_words,
            },
        };
        let points = context.tools.hub.call(action)?;
        if points.is_empty() {
            return Ok("No open points.".into());
        }
        let lines = points.iter().map(OpenPoint::in_words).collect::<Vec<_>>();
        Ok(lines.join("\n").into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::schema::schema_of;
    use serde_json::json;

    #[test]
    fn a_call_can_only_list_add_or_close() {
        let read = serde_json::from_value::<Points>;
        assert!(matches!(read(json!({})), Ok(Points::List {})));
        assert!(matches!(
            read(json!({"add":"Which?"})),
            Ok(Points::Add {
                waits_for: WaitsFor::Anybody,
                ..
            })
        ));
        assert!(matches!(
            read(json!({"add":"Which?", "for":"user"})),
            Ok(Points::Add {
                waits_for: WaitsFor::User,
                ..
            })
        ));
        assert!(matches!(
            read(json!({"close":12, "result":"Blue"})),
            Ok(Points::Close {
                close: 12,
                users_words: None,
                ..
            })
        ));
        assert!(matches!(
            read(json!({"close":12, "result":"Blue", "users_words":"Use blue"})),
            Ok(Points::Close { users_words: Some(words), .. }) if words == "Use blue"
        ));
        for invalid in [
            json!({"add":"Which?", "users_words":"Use blue"}),
            json!({"add":"Which?", "close":12, "result":"Blue"}),
            json!({"close":12, "result":"Blue", "for":"user"}),
            json!({"add":"Which?", "for":"Joe"}),
            json!({"close":12}),
            json!({"result":"Blue"}),
            json!({"for":"user"}),
        ] {
            assert!(read(invalid.clone()).is_err(), "{invalid}");
        }
    }

    #[test]
    fn every_form_is_offered_in_one_object() {
        let schema = schema_of::<Points>(&Choices::default());
        assert_eq!(schema["type"], "object");
        let fields = &schema["properties"];
        assert_eq!(fields["add"]["type"], "string");
        assert_eq!(fields["for"]["enum"], json!(["anybody", "user"]));
        assert_eq!(fields["close"]["type"], "integer");
        assert_eq!(fields["result"]["type"], "string");
        assert_eq!(fields["users_words"]["type"], "string");
        assert_eq!(schema["additionalProperties"], false);
    }
}
