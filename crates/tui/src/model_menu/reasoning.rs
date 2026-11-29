//! Reasoning-effort selector shared by the Act/Plan generation form.

/// Reasoning-effort selector state. `Off` serializes to "" (key preserved).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reasoning {
    Off,
    None,
    Minimal,
    Custom(String),
    Low,
    Medium,
    High,
    XHigh,
    Max,
}

impl Reasoning {
    pub fn label(&self) -> &str {
        match self {
            Reasoning::Off => "default",
            Reasoning::None => "none",
            Reasoning::Minimal => "minimal",
            Reasoning::Custom(value) => value,
            Reasoning::Low => "low",
            Reasoning::Medium => "medium",
            Reasoning::High => "high",
            Reasoning::XHigh => "xhigh",
            Reasoning::Max => "max",
        }
    }
    pub fn next(&self) -> Self {
        match self {
            Reasoning::Off => Reasoning::None,
            Reasoning::None => Reasoning::Minimal,
            Reasoning::Minimal => Reasoning::Low,
            Reasoning::Custom(_) => Reasoning::Off,
            Reasoning::Low => Reasoning::Medium,
            Reasoning::Medium => Reasoning::High,
            Reasoning::High => Reasoning::XHigh,
            Reasoning::XHigh => Reasoning::Max,
            Reasoning::Max => Reasoning::Off,
        }
    }
    pub fn prev(&self) -> Self {
        match self {
            Reasoning::Off => Reasoning::Max,
            Reasoning::Low => Reasoning::Minimal,
            Reasoning::Minimal => Reasoning::None,
            Reasoning::None => Reasoning::Off,
            Reasoning::Custom(_) => Reasoning::Off,
            Reasoning::Medium => Reasoning::Low,
            Reasoning::High => Reasoning::Medium,
            Reasoning::XHigh => Reasoning::High,
            Reasoning::Max => Reasoning::XHigh,
        }
    }
    pub fn from_config(v: Option<&str>) -> Self {
        match v.map(|s| s.trim().to_lowercase()).as_deref() {
            Some("none") => Reasoning::None,
            Some("minimal") => Reasoning::Minimal,
            Some("low") => Reasoning::Low,
            Some("medium") => Reasoning::Medium,
            Some("high") => Reasoning::High,
            Some("xhigh") => Reasoning::XHigh,
            Some("max") => Reasoning::Max,
            Some(value) if !value.is_empty() => Reasoning::Custom(v.unwrap().trim().to_owned()),
            _ => Reasoning::Off,
        }
    }
    pub fn to_option(&self) -> Option<String> {
        match self {
            Reasoning::Off => None,
            Reasoning::None => Some("none".into()),
            Reasoning::Minimal => Some("minimal".into()),
            Reasoning::Custom(value) => Some(value.clone()),
            Reasoning::Low => Some("low".into()),
            Reasoning::Medium => Some("medium".into()),
            Reasoning::High => Some("high".into()),
            Reasoning::XHigh => Some("xhigh".into()),
            Reasoning::Max => Some("max".into()),
        }
    }
}
