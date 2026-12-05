//! Export rules JSON to Parquet (port of `fashiondb/export_parquet.py`).

use crate::pyjson::truthy;
use crate::util::ensure_parent;
use anyhow::{anyhow, Result};
use parquet::data_type::{ByteArray, ByteArrayType, DoubleType};
use parquet::file::properties::WriterProperties;
use parquet::file::reader::{FileReader, SerializedFileReader};
use parquet::file::writer::SerializedFileWriter;
use parquet::record::Field;
use parquet::schema::parser::parse_message_type;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;

pub const JOIN_COLUMNS: [&str; 7] = [
    "id",
    "claim",
    "category",
    "formality",
    "confidence",
    "polarity",
    "strength",
];

#[derive(Debug, Clone, PartialEq)]
pub struct RuleRow {
    pub id: String,
    pub claim: String,
    pub category: String,
    pub formality: String,
    pub confidence: f64,
    pub polarity: String,
    pub strength: String,
}

fn or_str(v: Option<&Value>) -> Result<Option<String>> {
    match v {
        Some(x) if truthy(x) => match x {
            Value::String(s) => Ok(Some(s.clone())),
            // pyarrow would infer a non-string column here; mixed columns fail, uniform ones differ from us
            _ => Err(anyhow!(
                "non-string value {x} in a string column (type inference is not supported)"
            )),
        },
        _ => Ok(None),
    }
}

/// Python `float(x)` for JSON scalars.
fn py_float(v: &Value) -> Result<f64> {
    match v {
        Value::Number(n) => n.as_f64().ok_or_else(|| anyhow!("number out of range")),
        Value::Bool(b) => Ok(*b as i32 as f64),
        Value::String(s) => {
            let t = s.trim().replace('_', "");
            match t.to_lowercase().as_str() {
                "inf" | "+inf" | "infinity" | "+infinity" => Ok(f64::INFINITY),
                "-inf" | "-infinity" => Ok(f64::NEG_INFINITY),
                "nan" | "+nan" | "-nan" => Ok(f64::NAN),
                _ => t
                    .parse::<f64>()
                    .map_err(|_| anyhow!("could not convert string to float: '{s}'")),
            }
        }
        _ => Err(anyhow!(
            "float() argument must be a string or a real number"
        )),
    }
}

pub fn rules_to_rows(data: &Value) -> Result<Vec<RuleRow>> {
    let obj = data
        .as_object()
        .ok_or_else(|| anyhow!("'list' object has no attribute 'get'"))?;
    let rules: Vec<Value> = match obj.get("rules") {
        Some(Value::Array(a)) => a.clone(),
        Some(_) => return Err(anyhow!("rules is not a list")),
        None => vec![],
    };
    let mut rows = Vec::new();
    for r in &rules {
        let r = r
            .as_object()
            .ok_or_else(|| anyhow!("rule entry is not an object"))?;
        let ctx = match r.get("context") {
            Some(Value::Object(m)) => Some(m.clone()),
            Some(v) if !truthy(v) => None,
            Some(_) => return Err(anyhow!("context has no attribute 'get'")),
            None => None,
        };
        let first = |keys: &[Option<&Value>]| -> Result<String> {
            for k in keys {
                if let Some(s) = or_str(*k)? {
                    return Ok(s);
                }
            }
            Ok(String::new())
        };
        let ctx_level = ctx.as_ref().and_then(|c| c.get("dress_code_level"));
        let conf = match r.get("confidence") {
            Some(v) if truthy(v) => py_float(v)?,
            _ => 0.0,
        };
        rows.push(RuleRow {
            id: first(&[r.get("id")])?,
            claim: first(&[r.get("claim"), r.get("rule_text")])?,
            category: first(&[r.get("category")])?,
            formality: first(&[ctx_level, r.get("formality")])?,
            confidence: conf,
            polarity: first(&[r.get("polarity")])?,
            strength: first(&[r.get("strength")])?,
        });
    }
    Ok(rows)
}

const SCHEMA: &str = "message schema {
  OPTIONAL BYTE_ARRAY id (STRING);
  OPTIONAL BYTE_ARRAY claim (STRING);
  OPTIONAL BYTE_ARRAY category (STRING);
  OPTIONAL BYTE_ARRAY formality (STRING);
  OPTIONAL DOUBLE confidence;
  OPTIONAL BYTE_ARRAY polarity (STRING);
  OPTIONAL BYTE_ARRAY strength (STRING);
}";

pub fn write_parquet(rows: &[RuleRow], out: &Path) -> Result<()> {
    ensure_parent(out)?;
    // pyarrow's `Table.from_pylist([])` has no columns at all; mirror that for an empty export.
    let schema_txt = if rows.is_empty() {
        "message schema { }"
    } else {
        SCHEMA
    };
    let schema = Arc::new(parse_message_type(schema_txt)?);
    let file = std::fs::File::create(out)?;
    let mut w =
        SerializedFileWriter::new(file, schema, Arc::new(WriterProperties::builder().build()))?;
    {
        let mut rg = w.next_row_group()?;
        if !rows.is_empty() {
            let defs = vec![1i16; rows.len()];
            let strs: [Vec<ByteArray>; 6] = [
                rows.iter()
                    .map(|r| ByteArray::from(r.id.as_str()))
                    .collect(),
                rows.iter()
                    .map(|r| ByteArray::from(r.claim.as_str()))
                    .collect(),
                rows.iter()
                    .map(|r| ByteArray::from(r.category.as_str()))
                    .collect(),
                rows.iter()
                    .map(|r| ByteArray::from(r.formality.as_str()))
                    .collect(),
                rows.iter()
                    .map(|r| ByteArray::from(r.polarity.as_str()))
                    .collect(),
                rows.iter()
                    .map(|r| ByteArray::from(r.strength.as_str()))
                    .collect(),
            ];
            let confs: Vec<f64> = rows.iter().map(|r| r.confidence).collect();
            let mut col = 0;
            while let Some(mut c) = rg.next_column()? {
                match col {
                    4 => {
                        c.typed::<DoubleType>()
                            .write_batch(&confs, Some(&defs), None)?;
                    }
                    i => {
                        let idx = if i > 4 { i - 1 } else { i };
                        c.typed::<ByteArrayType>()
                            .write_batch(&strs[idx], Some(&defs), None)?;
                    }
                }
                c.close()?;
                col += 1;
            }
        }
        rg.close()?;
    }
    w.close()?;
    Ok(())
}

/// Read a parquet file back as `{"schema": [[name, type]], "rows": [{col: value}]}` (value-level view).
pub fn read_parquet_values(path: &Path) -> Result<Value> {
    let reader = SerializedFileReader::new(std::fs::File::open(path)?)?;
    let schema: Vec<Value> = reader
        .metadata()
        .file_metadata()
        .schema_descr()
        .columns()
        .iter()
        .map(|c| {
            let t = match c.physical_type() {
                parquet::basic::Type::BYTE_ARRAY => "string",
                parquet::basic::Type::DOUBLE => "double",
                parquet::basic::Type::INT64 => "int64",
                _ => "other",
            };
            json!([c.name(), t])
        })
        .collect();
    let mut rows = Vec::new();
    for row in reader.get_row_iter(None)? {
        let row = row?;
        let mut m = serde_json::Map::new();
        for (name, f) in row.get_column_iter() {
            let v = match f {
                Field::Str(s) => json!(s),
                Field::Double(d) => json!(d),
                Field::Long(i) => json!(i),
                Field::Null => Value::Null,
                other => json!(format!("{other}")),
            };
            m.insert(name.clone(), v);
        }
        rows.push(Value::Object(m));
    }
    Ok(json!({"schema": schema, "rows": rows}))
}

pub fn run(rules: &Path, out: &Path) -> Result<i32> {
    let data: Value = serde_json::from_str(&std::fs::read_to_string(rules)?)?;
    let rows = rules_to_rows(&data)?;
    write_parquet(&rows, out)?;
    println!("wrote {} rows \u{2192} {}", rows.len(), out.display());
    println!("join keys: {}", JOIN_COLUMNS.join(", "));
    Ok(0)
}
