use serde::{Deserialize, Serialize};

const DEFAULT_HEADED: &str = "alpine-desktop:spacesd";
const DEFAULT_HEADLESS: &str = "alpine-sandbox:headless";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Headed,
    Headless,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Headed => "headed",
            Kind::Headless => "headless",
        }
    }

    pub fn image(self) -> String {
        match self {
            Kind::Headed => {
                std::env::var("SANDBOX_IMAGE").unwrap_or_else(|_| DEFAULT_HEADED.into())
            }
            Kind::Headless => std::env::var("SANDBOX_IMAGE_HEADLESS")
                .unwrap_or_else(|_| DEFAULT_HEADLESS.into()),
        }
    }

    pub fn has_desktop(self) -> bool {
        matches!(self, Kind::Headed)
    }

    pub fn parse_ref(name: &str) -> Result<(Kind, String), String> {
        if !name.is_empty() && !name.starts_with('-') && !name.chars().any(char::is_whitespace) {
            let kind = if name == Kind::Headed.image() { Kind::Headed } else { Kind::Headless };
            return Ok((kind, name.to_string()));
        }
        Err(format!("invalid image reference {name:?}"))
    }

    pub fn of_image(reference: &str) -> Kind {
        if reference == Kind::Headless.image() {
            Kind::Headless
        } else {
            Kind::Headed
        }
    }
}

pub fn all_images() -> Vec<String> {
    vec![Kind::Headed.image(), Kind::Headless.image()]
}
