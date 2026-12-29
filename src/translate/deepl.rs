//! DeepL API v2.

use anyhow::{Context, Result};
use reqwest::header::{AUTHORIZATION, HeaderValue};
use reqwest::{Client, Url};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{TranslateError, TranslateFuture, Translator, authorization, clean, endpoint, fetch};
use crate::config::TranslateConfig;

/// Where the key in `DEEPL_API_KEY` belongs.
pub(super) const OFFICIAL: &[&str] = &["https://api.deepl.com", "https://api-free.deepl.com"];

pub struct DeepL {
    client: Client,
    url: Url,
    key: HeaderValue,
    source: Option<String>,
    target: String,
}

/// Keys of the free plan end in ":fx" and work on a host of their own.
pub(super) fn default_url(key: &str) -> &'static str {
    if key.ends_with(":fx") {
        "https://api-free.deepl.com"
    } else {
        "https://api.deepl.com"
    }
}

impl DeepL {
    pub fn new(
        client: Client,
        base: &Url,
        config: &TranslateConfig,
        key: Option<&str>,
    ) -> Result<Self> {
        let key = key.context("DeepL needs an API key")?;
        Ok(Self {
            client,
            url: endpoint(base, "v2/translate"),
            key: authorization("DeepL-Auth-Key", key)?,
            source: source_code(&config.source),
            target: target_code(&config.target),
        })
    }

    fn body(&self, text: &str) -> Value {
        let mut body = json!({ "text": [text], "target_lang": self.target });
        if let Some(source) = &self.source {
            body["source_lang"] = json!(source);
        }
        body
    }
}

impl Translator for DeepL {
    fn translate<'a>(&'a self, text: &'a str) -> TranslateFuture<'a> {
        Box::pin(async move {
            let request = self
                .client
                .post(self.url.clone())
                .header(AUTHORIZATION, self.key.clone())
                .json(&self.body(text));
            let answer: Answer = fetch(request).await?;
            let first = answer.translations.into_iter().next();
            clean(&first.ok_or(TranslateError::BadResponse)?.text)
        })
    }
}

#[derive(Deserialize)]
struct Answer {
    translations: Vec<Translation>,
}

#[derive(Deserialize)]
struct Translation {
    text: String,
}

fn normalized(code: &str) -> String {
    code.trim().to_ascii_uppercase().replace('_', "-")
}

/// Source languages have no regional variants.
fn source_code(code: &str) -> Option<String> {
    let code = normalized(code);
    let base = code.split('-').next().unwrap_or_default();
    (!base.is_empty()).then(|| base.into())
}

/// Plain English and Portuguese are deprecated as targets: they need a variant.
fn target_code(code: &str) -> String {
    match normalized(code).as_str() {
        "EN" => "EN-US".into(),
        "PT" => "PT-BR".into(),
        "ZH-CN" => "ZH-HANS".into(),
        "ZH-TW" => "ZH-HANT".into(),
        other => other.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_decides_the_host() {
        assert_eq!(default_url("abc:fx"), "https://api-free.deepl.com");
        assert_eq!(default_url("abc"), "https://api.deepl.com");
    }

    #[test]
    fn language_codes() {
        assert_eq!(source_code("zh_hant").as_deref(), Some("ZH"));
        assert_eq!(source_code("ko").as_deref(), Some("KO"));
        assert_eq!(source_code(" "), None);
        assert_eq!(target_code("en"), "EN-US");
        assert_eq!(target_code("en-gb"), "EN-GB");
        assert_eq!(target_code("ko"), "KO");
    }
}
