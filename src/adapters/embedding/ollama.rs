//! Ollama embedder: `POST {base_url}/api/embed` with an array `input`.

use super::{http_client, post_json_with_retry, validate_dimensions, INPUT_VERSION};
use crate::adapters::config::EmbeddingConfig;
use crate::domain::model::ModelRef;
use crate::ports::embedder::Embedder;
use anyhow::{Context, Result};
use async_trait::async_trait;
use reqwest::Client;
use serde::{Deserialize, Serialize};

const DEFAULT_BASE_URL: &str = "http://localhost:11434";

/// Embedder backed by a local or remote Ollama server.
pub struct OllamaEmbedder {
    client: Client,
    base_url: String,
    model: String,
    dimensions: usize,
}

impl OllamaEmbedder {
    /// Build from config; `base_url` defaults to `http://localhost:11434`.
    pub fn new(cfg: &EmbeddingConfig) -> Result<Self> {
        Ok(Self {
            client: http_client("Ollama")?,
            base_url: cfg
                .base_url
                .clone()
                .unwrap_or_else(|| DEFAULT_BASE_URL.into()),
            model: cfg.model.clone(),
            dimensions: cfg.dimensions,
        })
    }

    fn url(&self) -> String {
        format!("{}/api/embed", self.base_url.trim_end_matches('/'))
    }
}

#[derive(Serialize)]
struct Request<'a> {
    model: &'a str,
    input: &'a [String],
    truncate: bool,
}

#[derive(Deserialize)]
struct Response {
    embeddings: Vec<Vec<f32>>,
}

#[derive(Deserialize)]
struct ModelList {
    models: Vec<InstalledModel>,
}

#[derive(Deserialize)]
struct InstalledModel {
    name: String,
    digest: String,
}

/// Decode an Ollama `/api/embed` body into `expected` validated vectors.
fn parse_response(body: &str, expected: usize, dimensions: usize) -> Result<Vec<Vec<f32>>> {
    let response: Response =
        serde_json::from_str(body).context("failed to decode Ollama embeddings response")?;
    anyhow::ensure!(
        response.embeddings.len() == expected,
        "Ollama returned {} vectors for {expected} inputs",
        response.embeddings.len()
    );
    for v in &response.embeddings {
        validate_dimensions(v, dimensions)?;
    }
    Ok(response.embeddings)
}

#[async_trait]
impl Embedder for OllamaEmbedder {
    fn provider(&self) -> &'static str {
        "ollama"
    }
    fn model_id(&self) -> &str {
        &self.model
    }
    fn dimensions(&self) -> usize {
        self.dimensions
    }

    fn single_request_input_bytes(&self) -> Option<usize> {
        // Measured on the 2,048-token EmbeddingGemma model: 4,000 normalized
        // bytes caught all 11 rejected contract chunks and 242/252 rejected
        // application chunks. This only changes request scheduling; it is
        // deliberately not a truncation or chunking limit.
        (self.model.split(':').next() == Some("embeddinggemma")).then_some(4_000)
    }

    async fn model_ref(&self) -> Result<ModelRef> {
        let list: ModelList = self
            .client
            .get(format!("{}/api/tags", self.base_url.trim_end_matches('/')))
            .send()
            .await
            .context("resolve Ollama model revision")?
            .error_for_status()
            .context("list Ollama model revisions")?
            .json()
            .await
            .context("decode Ollama model list")?;
        let tag = if self
            .model
            .rsplit('/')
            .next()
            .is_some_and(|name| name.contains(':'))
        {
            self.model.clone()
        } else {
            format!("{}:latest", self.model)
        };
        let model = list
            .models
            .into_iter()
            .find(|entry| entry.name == tag || entry.name == self.model)
            .with_context(|| format!("Ollama model {tag} is unavailable"))?;
        anyhow::ensure!(
            model.digest.len() == 64 && model.digest.bytes().all(|b| b.is_ascii_hexdigit()),
            "Ollama model {tag} has no valid revision digest"
        );
        Ok(ModelRef {
            provider: self.provider().into(),
            model_id: format!("{tag}@{}#chaos-strict-v1#{INPUT_VERSION}", model.digest),
            dimensions: self.dimensions,
        })
    }

    async fn embed(&self, input: &str) -> Result<Vec<f32>> {
        Ok(self.embed_batch(&[input.to_string()]).await?.remove(0))
    }

    async fn embed_batch(&self, inputs: &[String]) -> Result<Vec<Vec<f32>>> {
        if inputs.is_empty() {
            return Ok(Vec::new());
        }
        let body = post_json_with_retry(
            &self.client,
            &self.url(),
            None,
            &Request {
                model: &self.model,
                input: inputs,
                truncate: false,
            },
            "Ollama",
        )
        .await?;
        parse_response(&body, inputs.len(), self.dimensions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::config::EmbeddingProvider;

    #[tokio::test]
    async fn same_tag_changed_revision_has_different_storage_identity() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let task = tokio::spawn(async move {
            for digit in ["a", "b"] {
                let (mut stream, _) = server.accept().await.unwrap();
                let mut buf = [0; 2048];
                let count = stream.read(&mut buf).await.unwrap();
                assert!(String::from_utf8_lossy(&buf[..count]).starts_with("GET /api/tags "));
                let body = serde_json::json!({"models": [
                    {"name":"m:latest", "digest":digit.repeat(64)}
                ]})
                .to_string();
                stream.write_all(format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                ).as_bytes()).await.unwrap();
            }
        });
        let config = EmbeddingConfig {
            provider: EmbeddingProvider::Ollama,
            model: "m".into(),
            dimensions: 768,
            base_url: Some(format!("http://{address}")),
            revision: None,
        };
        let embedder = std::sync::Arc::new(OllamaEmbedder::new(&config).unwrap());
        assert_eq!(embedder.model_id(), "m");
        let first = embedder.model_ref().await.unwrap();
        let second = embedder.model_ref().await.unwrap();
        assert!(first.model_id.ends_with("#chaos-strict-v1#context-v1"));
        assert_ne!(
            first, second,
            "a mutable tag must not reuse a different revision's vectors"
        );
        task.await.unwrap();
    }

    #[test]
    fn request_body_shape() {
        let inputs = vec!["a".to_string(), "b".to_string()];
        let json = serde_json::to_value(Request {
            model: "m",
            input: &inputs,
            truncate: false,
        })
        .unwrap();
        assert_eq!(
            json,
            serde_json::json!({"model": "m", "input": ["a", "b"], "truncate": false})
        );
    }

    #[test]
    fn url_trims_trailing_slash() {
        let cfg = EmbeddingConfig {
            provider: EmbeddingProvider::Ollama,
            model: "m".into(),
            dimensions: 3,
            base_url: Some("http://h:1/".into()),
            revision: None,
        };
        assert_eq!(
            OllamaEmbedder::new(&cfg).unwrap().url(),
            "http://h:1/api/embed"
        );
    }

    #[test]
    fn large_input_hint_is_specific_to_measured_model() {
        for (model, expected) in [
            ("embeddinggemma", Some(4_000)),
            ("embeddinggemma:latest", Some(4_000)),
            ("nomic-embed-text", None),
        ] {
            let cfg = EmbeddingConfig {
                provider: EmbeddingProvider::Ollama,
                model: model.into(),
                dimensions: 768,
                base_url: None,
                revision: None,
            };
            assert_eq!(
                OllamaEmbedder::new(&cfg)
                    .unwrap()
                    .single_request_input_bytes(),
                expected
            );
        }
    }

    #[test]
    fn response_parsing_validates() {
        let ok = parse_response(r#"{"embeddings":[[1,2,3],[4,5,6]]}"#, 2, 3).unwrap();
        assert_eq!(ok, vec![vec![1.0, 2.0, 3.0], vec![4.0, 5.0, 6.0]]);
        assert!(parse_response(r#"{"embeddings":[[1,2,3]]}"#, 2, 3).is_err());
        assert!(parse_response(r#"{"embeddings":[[1,2]]}"#, 1, 3).is_err());
    }
}
