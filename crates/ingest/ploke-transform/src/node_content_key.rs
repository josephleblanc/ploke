//! Side relation `node_content_key` for location-independent embeddable-node identity.

use cozo::{DataValue, Db, MemStorage, ScriptMutability, UuidWrapper};
use ploke_core::ContentKey;
use std::collections::BTreeMap;
use syn_parser::parser::nodes::{AnyNodeId, ToCozoUuid};

use crate::error::TransformError;
use crate::schema::{ensure_node_content_key_relation, meta::NodeContentKeySchema};

/// Embeddable nodes may supply a content key at transform time (populated by the parser in W2).
/// Default returns `None` until node structs carry `content_key`.
pub trait EmbeddableContentKey {
    fn embeddable_content_key(&self) -> Option<ContentKey> {
        None
    }
}

/// Insert `node_content_key` when a content key is present; skip when absent.
pub(crate) fn insert_node_content_key(
    db: &Db<MemStorage>,
    node_id: AnyNodeId,
    content_key: Option<ContentKey>,
) -> Result<(), TransformError> {
    let Some(ck) = content_key else {
        return Ok(());
    };
    ensure_node_content_key_relation(db)?;
    let schema = NodeContentKeySchema::SCHEMA;
    let params = BTreeMap::from([
        (schema.node_id().to_string(), node_id.to_cozo_uuid()),
        (
            schema.content_key().to_string(),
            DataValue::Uuid(UuidWrapper(ck.0)),
        ),
    ]);
    let script = schema.script_put(&params);
    db.run_script(&script, params, ScriptMutability::Mutable)?;
    Ok(())
}
