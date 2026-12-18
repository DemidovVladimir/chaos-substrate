//! Persistent graph schema and dimension-scoped native search indexes.
use anyhow::{ensure, Result};
use relate::Connection;

pub const VERSION: i64 = 1;

const SCHEMA: &[&str] = &[
    "CREATE CONSTRAINT code_schema_key IF NOT EXISTS FOR (n:CodeSchema) REQUIRE n.key IS UNIQUE",
    "CREATE CONSTRAINT code_repo_id IF NOT EXISTS FOR (n:CodeRepo) REQUIRE n.id IS UNIQUE",
    "CREATE CONSTRAINT code_repo_path IF NOT EXISTS FOR (n:CodeRepo) REQUIRE n.root_path IS UNIQUE",
    "CREATE CONSTRAINT code_file_id IF NOT EXISTS FOR (n:CodeFile) REQUIRE n.id IS UNIQUE",
    "CREATE CONSTRAINT code_file_path IF NOT EXISTS FOR (n:CodeFile) REQUIRE n.repo_path IS UNIQUE",
    "CREATE INDEX code_file_repo IF NOT EXISTS FOR (n:CodeFile) ON (n.repo_id)",
    "CREATE CONSTRAINT code_node_id IF NOT EXISTS FOR (n:CodeNode) REQUIRE n.id IS UNIQUE",
    "CREATE CONSTRAINT code_node_stable IF NOT EXISTS FOR (n:CodeNode) REQUIRE n.repo_stable IS UNIQUE",
    "CREATE INDEX code_node_repo IF NOT EXISTS FOR (n:CodeNode) ON (n.repo_id)",
    "CREATE INDEX code_node_file IF NOT EXISTS FOR (n:CodeNode) ON (n.file_id)",
    "CREATE INDEX code_node_kind IF NOT EXISTS FOR (n:CodeNode) ON (n.kind)",
    "CREATE INDEX code_node_coordinate IF NOT EXISTS FOR (n:CodeNode) ON (n.qualified_name)",
    "CREATE CONSTRAINT code_edge_id IF NOT EXISTS FOR ()-[e:CODE_EDGE]-() REQUIRE e.id IS UNIQUE",
    "CREATE CONSTRAINT code_edge_key IF NOT EXISTS FOR ()-[e:CODE_EDGE]-() REQUIRE e.edge_key IS UNIQUE",
    "CREATE CONSTRAINT code_chunk_id IF NOT EXISTS FOR (n:CodeChunk) REQUIRE n.id IS UNIQUE",
    "CREATE INDEX code_chunk_repo IF NOT EXISTS FOR (n:CodeChunk) ON (n.repo_id)",
    "CREATE INDEX code_chunk_file IF NOT EXISTS FOR (n:CodeChunk) ON (n.file_id)",
    "CREATE INDEX code_chunk_node IF NOT EXISTS FOR (n:CodeChunk) ON (n.node_id)",
    "CREATE FULLTEXT INDEX code_words IF NOT EXISTS FOR (n:CodeChunk) ON EACH [n.header, n.body, n.identifier_terms] OPTIONS {indexConfig: {`fulltext.analyzer`: 'english'}}",
    "CREATE CONSTRAINT code_embedding_key IF NOT EXISTS FOR (n:CodeEmbedding) REQUIRE n.key IS UNIQUE",
    "CREATE INDEX code_embedding_repo IF NOT EXISTS FOR (n:CodeEmbedding) ON (n.repo_id)",
    "CREATE INDEX code_embedding_chunk IF NOT EXISTS FOR (n:CodeEmbedding) ON (n.chunk_id)",
    "CREATE INDEX code_embedding_model IF NOT EXISTS FOR (n:CodeEmbedding) ON (n.model_key)",
    "CREATE CONSTRAINT code_community_id IF NOT EXISTS FOR (n:CodeCommunity) REQUIRE n.id IS UNIQUE",
    "CREATE INDEX code_community_repo IF NOT EXISTS FOR (n:CodeCommunity) ON (n.repo_id)",
    "CREATE INDEX code_community_summary IF NOT EXISTS FOR (n:CodeCommunity) ON (n.summary_hash)",
    "CREATE CONSTRAINT code_summary_key IF NOT EXISTS FOR (n:CodeSummaryEmbedding) REQUIRE n.key IS UNIQUE",
    "CREATE INDEX code_summary_repo IF NOT EXISTS FOR (n:CodeSummaryEmbedding) ON (n.repo_id)",
    "CREATE INDEX code_summary_model IF NOT EXISTS FOR (n:CodeSummaryEmbedding) ON (n.model_key)",
];

pub fn initialize(conn: &mut Connection) -> Result<()> {
    for statement in SCHEMA {
        conn.query(statement)?;
    }
    conn.query(&format!(
        "CREATE (:CodeSchema {{key:'chaos-code', version:{VERSION}}})"
    ))?;
    Ok(())
}

pub fn verify(conn: &mut Connection) -> Result<()> {
    let rows = conn
        .query("MATCH (n:CodeSchema {key:'chaos-code'}) RETURN n.version")?
        .rows;
    ensure!(
        rows == [vec![relate::Value::Int(VERSION)]],
        "not a supported Chaos code graph; create a new index or migrate it explicitly"
    );
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VectorKind {
    Chunk,
    Summary,
}

impl VectorKind {
    pub fn label(self, dimensions: usize) -> String {
        match self {
            Self::Chunk => format!("CodeEmbeddingD{dimensions}"),
            Self::Summary => format!("CodeSummaryEmbeddingD{dimensions}"),
        }
    }

    pub fn index_name(self, dimensions: usize) -> String {
        match self {
            Self::Chunk => format!("code_embedding_d{dimensions}"),
            Self::Summary => format!("code_summary_d{dimensions}"),
        }
    }

    pub fn create_index(self, conn: &mut Connection, dimensions: usize) -> Result<()> {
        ensure!(
            (1..=4096).contains(&dimensions),
            "Relate vector dimensions must be 1..=4096"
        );
        let label = self.label(dimensions);
        let name = self.index_name(dimensions);
        let filters = match self {
            Self::Chunk => "n.repo_id, n.model_key, n.file_id",
            Self::Summary => "n.repo_id, n.model_key",
        };
        conn.query(&format!(
            "CREATE VECTOR INDEX {name} IF NOT EXISTS FOR (n:{label}) ON (n.embedding) WITH [{filters}] OPTIONS {{indexConfig: {{`vector.dimensions`: {dimensions}, `vector.similarity_function`: 'cosine', `vector.quantization.type`: 'NONE'}}}}"
        ))?;
        // Range postings on the same dimension label let the native search
        // restrict candidates by project/model before exact cosine scoring.
        let properties = match self {
            Self::Chunk => &["repo_id", "model_key", "file_id"][..],
            Self::Summary => &["repo_id", "model_key"][..],
        };
        for property in properties {
            conn.query(&format!(
                "CREATE INDEX {name}_{property} IF NOT EXISTS FOR (n:{label}) ON (n.{property})"
            ))?;
        }
        Ok(())
    }

    pub fn exists(self, conn: &mut Connection, dimensions: usize) -> Result<bool> {
        let name = self.index_name(dimensions);
        let rows = conn
            .query("SHOW VECTOR INDEXES YIELD name RETURN name")?
            .rows;
        Ok(rows
            .iter()
            .any(|row| row.first().and_then(relate::Value::as_string) == Some(name.as_str())))
    }
}
