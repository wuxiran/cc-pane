//! Participates in the same host lease as the binding it delivers. Never ack a
//! queued item by taking it from RAM: only delete after delivery or explicit expiry.
use super::TaskBindingRepository;
use rusqlite::{params, TransactionBehavior};
use serde::Serialize;

pub struct DeliveryStore<'a>(&'a TaskBindingRepository);

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryRow {
    pub id: String,
    pub target: String,
    pub kind: String,
    pub state: String,
    pub created_at: String,
    #[serde(skip_serializing)]
    pub body: String,
}

impl TaskBindingRepository {
    pub fn deliveries(&self) -> DeliveryStore<'_> {
        DeliveryStore(self)
    }
}

impl DeliveryStore<'_> {
    pub fn list(&self, state: &str) -> Result<Vec<DeliveryRow>, String> {
        self.0.db.read(|db| db.query_rows(
            "SELECT id,target,kind,state,created_at,body FROM orchestration_deliveries WHERE state=?1 ORDER BY seq",
            [state], |r| Ok(DeliveryRow{id:r.get(0)?, target:r.get(1)?,kind:r.get(2)?,state:r.get(3)?,created_at:r.get(4)?,body:r.get(5)?})
        ).map_err(|e|e.to_string()))
    }

    // Replacing an older revision/overflow and accepting its successor commit together.
    pub fn put(
        &self,
        id: &str,
        target: &str,
        kind: &str,
        payload: &impl Serialize,
        removed: &[&str],
    ) -> Result<(), String> {
        let body = serde_json::to_string(payload).map_err(|e| e.to_string())?;
        if body.len() > 2 * 1024 * 1024 {
            return Err("delivery exceeds 2 MiB".into());
        }
        let state = if kind == "inform" { "inbox" } else { "queued" };
        self.0.writer.write_tx(&self.0.db,TransactionBehavior::Immediate, |db| {
            for key in removed {
                db.execute("DELETE FROM orchestration_deliveries WHERE id=?1 AND state='queued'",[*key]).map_err(|e|e.to_string())?;
            }
            let changed=db.execute("INSERT INTO orchestration_deliveries(id,target,kind,state,body) VALUES (?1,?2,?3,?4,?5)
                ON CONFLICT(id) DO UPDATE SET body=excluded.body
                WHERE state='queued' AND target=excluded.target AND kind=excluded.kind",params![id,target,kind,state,body]).map_err(|e|e.to_string())?;
            if changed==0 {return Err("delivery is paused".into());}
            Ok(())
        })
    }

    pub fn pause(&self, target: &str, kind: &str) -> Result<usize, String> {
        self.0.writer.write(&self.0.db,|db|db.execute(
            "UPDATE orchestration_deliveries SET state='paused' WHERE target=?1 AND kind=?2 AND state='queued'",
            [target,kind]).map_err(|e|e.to_string()))
    }

    pub fn finish(&self, id: &str, state: &str) -> Result<bool, String> {
        self.0.writer.write(&self.0.db, |db| {
            db.execute(
                "DELETE FROM orchestration_deliveries WHERE id=?1 AND state=?2",
                [id, state],
            )
            .map(|n| n == 1)
            .map_err(|e| e.to_string())
        })
    }

    pub fn resume(
        &self,
        id: &str,
        new_id: &str,
        target: &str,
        payload: &impl Serialize,
    ) -> Result<(), String> {
        let body = serde_json::to_string(payload).map_err(|e| e.to_string())?;
        self.0.writer.write(&self.0.db,|db|{
            let n=db.execute("UPDATE orchestration_deliveries SET target=?2,body=?3,id=?4,state='queued',created_at=CURRENT_TIMESTAMP WHERE id=?1 AND state='paused'",params![id,target,body,new_id]).map_err(|e|e.to_string())?;
            if n!=1 {return Err("delivery already resolved".into());}
            Ok(())
        })
    }
}
