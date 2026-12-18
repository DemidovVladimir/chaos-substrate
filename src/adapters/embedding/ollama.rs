//! Ollama embedder: `POST {base_url}/api/embed` with an array `input`.

use super::{http_client, post_json_with_retry, validate_dimensions};
use crate::adapters::config::EmbeddingConfig;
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
}

#[derive(Deserialize)]
struct Response {
    embeddings: Vec<Vec<f32>>,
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
        };
        let embedder = OllamaEmbedder::new(&config).unwrap();
        let first = embedder.model_ref();
        let second = embedder.model_ref();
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
        })
        .unwrap();
        assert_eq!(json, serde_json::json!({"model": "m", "input": ["a", "b"]}));
    }

    #[test]
    fn url_trims_trailing_slash() {
        let cfg = EmbeddingConfig {
            provider: EmbeddingProvider::Ollama,
            model: "m".into(),
            dimensions: 3,
            base_url: Some("http://h:1/".into()),
        };
        assert_eq!(
            OllamaEmbedder::new(&cfg).unwrap().url(),
            "http://h:1/api/embed"
        );
    }

    #[test]
    fn response_parsing_validates() {
        let ok = parse_response(r#"{"embeddings":[[1,2,3],[4,5,6]]}"#, 2, 3).unwrap();
        assert_eq!(ok, vec![vec![1.0, 2.0, 3.0], vec![4.0, 5.0, 6.0]]);
        assert!(parse_response(r#"{"embeddings":[[1,2,3]]}"#, 2, 3).is_err());
        assert!(parse_response(r#"{"embeddings":[[1,2]]}"#, 1, 3).is_err());
    }
}
