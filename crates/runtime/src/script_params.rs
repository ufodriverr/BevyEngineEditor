//! Script parameters: values a script declares with `param("speed", 3.0)`,
//! shown in the Inspector and saved with the scene (like Unity's serialized
//! fields). The scripting crate fills the list from the script source and
//! keeps the values you set; the editor draws one row per parameter.

use bevy::prelude::*;

/// The value of one parameter. Its kind comes from the default in the script.
#[derive(Reflect, Clone, Debug, PartialEq)]
#[reflect(Default, Debug, Clone, PartialEq)]
pub enum ParamValue {
    Number(f64),
    Bool(bool),
    Text(String),
    Vec3(Vec3),
}

impl Default for ParamValue {
    fn default() -> Self {
        Self::Number(0.0)
    }
}

impl ParamValue {
    pub fn same_kind(&self, other: &ParamValue) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }
}

#[derive(Reflect, Clone, Debug, PartialEq, Default)]
#[reflect(Default, Debug, Clone, PartialEq)]
pub struct ScriptParam {
    pub name: String,
    pub value: ParamValue,
}

/// The parameters of one script instance, in declaration order.
#[derive(Reflect, Clone, Debug, PartialEq, Default)]
#[reflect(Default, Debug, Clone, PartialEq)]
pub struct ScriptParams(pub Vec<ScriptParam>);

impl ScriptParams {
    pub fn get(&self, name: &str) -> Option<&ParamValue> {
        self.0.iter().find(|p| p.name == name).map(|p| &p.value)
    }

    /// Keep values already set (same name and kind); take everything else from
    /// `declared`. Parameters the script no longer declares are dropped.
    pub fn merged_with(&self, declared: &[ScriptParam]) -> ScriptParams {
        ScriptParams(
            declared
                .iter()
                .map(|d| match self.0.iter().find(|p| p.name == d.name && p.value.same_kind(&d.value)) {
                    Some(existing) => existing.clone(),
                    None => d.clone(),
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(name: &str, value: ParamValue) -> ScriptParam {
        ScriptParam { name: name.into(), value }
    }

    #[test]
    fn merge_keeps_set_values_and_follows_the_script() {
        let set = ScriptParams(vec![p("speed", ParamValue::Number(9.0)), p("old", ParamValue::Bool(true))]);
        let declared = [p("speed", ParamValue::Number(3.0)), p("label", ParamValue::Text("hi".into()))];
        let merged = set.merged_with(&declared);
        assert_eq!(merged.0, vec![p("speed", ParamValue::Number(9.0)), p("label", ParamValue::Text("hi".into()))]);
    }

    #[test]
    fn merge_resets_a_value_whose_kind_changed() {
        let set = ScriptParams(vec![p("on", ParamValue::Number(1.0))]);
        let merged = set.merged_with(&[p("on", ParamValue::Bool(false))]);
        assert_eq!(merged.get("on"), Some(&ParamValue::Bool(false)));
    }
}
