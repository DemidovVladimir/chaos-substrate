//! Port: real vector embeddings. No mock/fake/random implementation may exist
//! in runtime code; tests use scripted vectors behind this trait only.

use crate::domain::model::ModelRef;
use anyhow::Result;
use async_trait::async_trait;
use std::sync::Arc;

/// Provider rejected the full input because it exceeded the model's context.
#[derive(Debug)]
pub struct InputTooLong(pub String);

impl std::fmt::Display for InputTooLong {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for InputTooLong {}

#[async_trait]
pub trait Embedder: Send + Sync {
    fn provider(&self) -> &'static str;
    fn model_id(&self) -> &str;
    fn dimensions(&self) -> usize;

    /// Optional normalized input byte length at which this model benefits
    /// from isolated requests. This is a scheduling hint, not a context limit.
    fn single_request_input_bytes(&self) -> Option<usize> {
        None
    }

    /// Storage identity of the effective model, including any revision
    /// and input-format policy supplied by the provider adapter.
    async fn model_ref(&self) -> Result<ModelRef> {
        Ok(ModelRef {
            provider: self.provider().to_string(),
            model_id: self.model_id().to_string(),
            dimensions: self.dimensions(),
        })
    }

    async fn ensure_model(&self, expected: &ModelRef) -> Result<()> {
        anyhow::ensure!(
            self.model_ref().await? == *expected,
            "embedding model changed during the operation; retry with a stable model"
        );
        Ok(())
    }

    async fn embed(&self, input: &str) -> Result<Vec<f32>>;

    /// Embed several texts in one provider request where supported. Output
    /// order = input order. Default: sequential single calls.
    async fn embed_batch(&self, inputs: &[String]) -> Result<Vec<Vec<f32>>> {
        let mut out = Vec::with_capacity(inputs.len());
        for input in inputs {
            out.push(self.embed(input).await?);
        }
        Ok(out)
    }
}

#[async_trait]
impl<E: Embedder + ?Sized> Embedder for Arc<E> {
    fn provider(&self) -> &'static str {
        (**self).provider()
    }
    fn model_id(&self) -> &str {
        (**self).model_id()
    }
    fn dimensions(&self) -> usize {
        (**self).dimensions()
    }
    fn single_request_input_bytes(&self) -> Option<usize> {
        (**self).single_request_input_bytes()
    }
    async fn model_ref(&self) -> Result<ModelRef> {
        (**self).model_ref().await
    }
    async fn embed(&self, input: &str) -> Result<Vec<f32>> {
        (**self).embed(input).await
    }
    async fn embed_batch(&self, inputs: &[String]) -> Result<Vec<Vec<f32>>> {
        (**self).embed_batch(inputs).await
    }
}
