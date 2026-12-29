//! 强类型只读视图：transcript / provider item 的 `type` 字段（`item["type"]`）。
//!
//! 只读取、不序列化、不复制底层 JSON：字节等价的写路径（`transcript.json`、请求体）完全不受影响。分类结果与
//! 旧代码 `item.get("type").and_then(Value::as_str) == Some("...")` 一致：缺失或非字符串的类型归 `Other`，
//! 未知字符串也归 `Other`。字段名常量同样只是上游 JSON 的键本身，不做改名。

use serde_json::Value;

/// 常用的 item 字段名（值就是上游 JSON 的键）。
pub mod key {
    pub const TYPE: &str = "type";
    pub const ROLE: &str = "role";
    pub const CONTENT: &str = "content";
    pub const CALL_ID: &str = "call_id";
    pub const NAME: &str = "name";
    pub const ARGUMENTS: &str = "arguments";
    pub const OUTPUT: &str = "output";
    pub const TOOL_USE_ID: &str = "tool_use_id";
    pub const ID: &str = "id";
    pub const TEXT: &str = "text";
    pub const DEADLINE: &str = "deadline";
    pub const SUMMARY: &str = "summary";
    pub const ENCRYPTED_CONTENT: &str = "encrypted_content";
}

/// item 的 `type` 分类（只列运行期实际比较的类型；未知值与缺失/非字符串都归 [`ItemKind::Other`]）。
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    Message,
    FunctionCall,
    FunctionCallOutput,
    ToolUse,
    ToolResult,
    Reasoning,
    ReasoningDeadline,
    InputText,
    OutputText,
    InputImage,
    Image,
    ImageUrl,
    Text,
    Refusal,
    Other,
}

impl ItemKind {
    /// 从 `type` 字段的原始字符串分类。`None`（缺失/非字符串）与未知字符串都归 `Other`。
    pub fn from_type(value: Option<&str>) -> Self {
        match value {
            Some("message") => Self::Message,
            Some("function_call") => Self::FunctionCall,
            Some("function_call_output") => Self::FunctionCallOutput,
            Some("tool_use") => Self::ToolUse,
            Some("tool_result") => Self::ToolResult,
            Some("reasoning") => Self::Reasoning,
            Some("reasoning_deadline") => Self::ReasoningDeadline,
            Some("input_text") => Self::InputText,
            Some("output_text") => Self::OutputText,
            Some("input_image") => Self::InputImage,
            Some("image") => Self::Image,
            Some("image_url") => Self::ImageUrl,
            Some("text") => Self::Text,
            Some("refusal") => Self::Refusal,
            _ => Self::Other,
        }
    }

    /// 一个 JSON 对象（item 或 content part）的分类：读 `type` 字段，缺失/非字符串归 `Other`。
    pub fn of(value: &Value) -> Self {
        Self::from_type(value.get(key::TYPE).and_then(Value::as_str))
    }

    /// 已拆成对象的同一分类（`Value::Object(map)` 分支里不必再包一个 `Value`）。
    pub fn of_map(map: &serde_json::Map<String, Value>) -> Self {
        Self::from_type(map.get(key::TYPE).and_then(Value::as_str))
    }

    /// 上游的字符串写法；`Other` 没有固定写法，返回 `None`。
    pub fn as_str(self) -> Option<&'static str> {
        match self {
            Self::Message => Some("message"),
            Self::FunctionCall => Some("function_call"),
            Self::FunctionCallOutput => Some("function_call_output"),
            Self::ToolUse => Some("tool_use"),
            Self::ToolResult => Some("tool_result"),
            Self::Reasoning => Some("reasoning"),
            Self::ReasoningDeadline => Some("reasoning_deadline"),
            Self::InputText => Some("input_text"),
            Self::OutputText => Some("output_text"),
            Self::InputImage => Some("input_image"),
            Self::Image => Some("image"),
            Self::ImageUrl => Some("image_url"),
            Self::Text => Some("text"),
            Self::Refusal => Some("refusal"),
            Self::Other => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn item_kind_matches_the_string_comparisons_it_replaces() {
        for (value, kind) in [
            (json!({"type": "message"}), ItemKind::Message),
            (json!({"type": "function_call"}), ItemKind::FunctionCall),
            (json!({"type": "function_call_output"}), ItemKind::FunctionCallOutput),
            (json!({"type": "tool_use"}), ItemKind::ToolUse),
            (json!({"type": "tool_result"}), ItemKind::ToolResult),
            (json!({"type": "reasoning"}), ItemKind::Reasoning),
            (json!({"type": "reasoning_deadline"}), ItemKind::ReasoningDeadline),
            (json!({"type": "input_text"}), ItemKind::InputText),
            (json!({"type": "output_text"}), ItemKind::OutputText),
            (json!({"type": "input_image"}), ItemKind::InputImage),
            (json!({"type": "image"}), ItemKind::Image),
            (json!({"type": "image_url"}), ItemKind::ImageUrl),
            (json!({"type": "text"}), ItemKind::Text),
            (json!({"type": "refusal"}), ItemKind::Refusal),
        ] {
            assert_eq!(ItemKind::of(&value), kind);
            assert_eq!(ItemKind::from_type(kind.as_str()), kind);
            assert_eq!(value.get("type").and_then(Value::as_str), kind.as_str());
        }
        let object = json!({"type": "message"});
        assert_eq!(ItemKind::of_map(object.as_object().unwrap()), ItemKind::Message);
    }

    #[test]
    fn missing_non_string_and_unknown_types_are_other() {
        assert_eq!(ItemKind::of(&json!({})), ItemKind::Other);
        assert_eq!(ItemKind::of(&json!({"type": 5})), ItemKind::Other);
        assert_eq!(ItemKind::of(&json!({"type": "custom_thing"})), ItemKind::Other);
        assert_eq!(ItemKind::of(&json!("message")), ItemKind::Other);
        assert_eq!(ItemKind::Other.as_str(), None);
    }
}
