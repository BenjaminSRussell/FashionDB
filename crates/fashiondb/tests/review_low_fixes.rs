//! Regression test: without an explicit model, similarity must compare only vectors from the
//! query's own model. Mixing models zipped unrelated vector spaces into the ranking.
use anyhow::Result;
use fashiondb::embeddings::{ensure_embeddings_schema, pack, similar, Embedder};
use rusqlite::{params, Connection};

struct Fixed(&'static str, Vec<f64>);

impl Embedder for Fixed {
    fn embed(&self, _text: &str, _model: Option<&str>, _dim: usize) -> Result<(String, Vec<f64>)> {
        Ok((self.0.to_string(), self.1.clone()))
    }
}

#[test]
fn similarity_without_a_model_ignores_vectors_from_other_models() {
    let conn = Connection::open_in_memory().unwrap();
    ensure_embeddings_schema(&conn).unwrap();
    // Same owner type, two models. Under "old" the vector points along the query and would score 1.0.
    for (id, model, v) in [
        ("a", "hash-v1", vec![1.0, 0.0]),
        ("b", "ollama-x", vec![0.0, 1.0]),
    ] {
        conn.execute(
            "INSERT INTO embeddings (owner_type, owner_id, model, dim, vector) VALUES ('rule', ?1, ?2, 2, ?3)",
            params![id, model, pack(&v)],
        )
        .unwrap();
    }
    let emb = Fixed("hash-v1", vec![1.0, 0.0]);
    let hits = similar(&conn, &emb, "q", "rule", 5, None).unwrap();
    assert_eq!(
        hits.len(),
        1,
        "only the current model's vectors may be ranked: {hits:?}"
    );
    assert_eq!(hits[0].owner_id, "a");
    assert_eq!(hits[0].model, "hash-v1");
}
