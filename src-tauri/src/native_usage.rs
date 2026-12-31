use rusqlite::{params, Connection, OpenFlags};
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::Path};

pub fn compare_days(db_path: &Path, native: &Value) -> Result<Value, String> {
    let scope = native["scope"].as_str().ok_or("account_unverified")?;
    let Some(buckets) = native["dailyUsageBuckets"].as_array() else {
        return Ok(Value::Null);
    };
    let mut daily = BTreeMap::new();
    for bucket in buckets {
        if let (Some(day), Some(tokens)) = (
            bucket["startDate"]
                .as_str()
                .and_then(|day| chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").ok()),
            bucket["tokens"].as_u64(),
        ) {
            daily.insert(day, tokens);
        }
    }
    let (Some((first, _)), Some((last, _))) = (daily.first_key_value(), daily.last_key_value())
    else {
        return Ok(json!([]));
    };
    let start = first.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp();
    let observed_at = native["observedAt"].as_i64().ok_or("missing_read_time")?;
    let end = (last.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp() + 86400)
        .min(observed_at.saturating_add(1));
    let db = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|_| "local_database_unavailable")?;
    let has_evidence: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='response_evidence_v2')", [], |r|r.get(0)).map_err(|_|"local_schema_unavailable")?;
    let measured = "SELECT u.at,u.noncached+u.cached+u.output AS raw,u.noncached+u.output AS cli
      FROM bounded b CROSS JOIN usage u ON u.at>b.prev AND u.at<=b.at
      WHERE u.id LIKE 'response:%' AND u.id NOT LIKE 'response:anonymous:%'
      AND NOT EXISTS(SELECT 1 FROM usage_superseded s WHERE s.id=u.id)";
    let calls = if has_evidence {
        format!("{measured} AND NOT EXISTS(SELECT 1 FROM response_evidence_v2 e WHERE e.id=u.id) AND NOT EXISTS(SELECT 1 FROM usage_superseded_v2 x WHERE x.id=u.id)
      UNION ALL SELECT e.at,e.raw,CASE WHEN NOT json_extract(e.usage_json,'$.cache_missing') THEN e.raw-json_extract(e.usage_json,'$.cache') END
      FROM bounded b CROSS JOIN response_evidence_v2 e ON e.at>b.prev AND e.at<=b.at
      WHERE e.id LIKE 'response:%' AND e.id NOT LIKE 'response:anonymous:%' AND e.model_source!='conflict' AND NOT EXISTS(SELECT 1 FROM usage_superseded_v2 x WHERE x.id=e.id)")
    } else {
        measured.to_owned()
    };
    let sql = format!("WITH readings AS (SELECT at,MIN(scope) scope,MIN(epoch) epoch,COUNT(*) n FROM account_ticks WHERE at>=?2-90 AND at<?3 GROUP BY at), ticks AS (
        SELECT at,scope,epoch,n,LAG(n) OVER w prior_n,LAG(at) OVER w prev,LAG(scope) OVER w prior_scope,LAG(epoch) OVER w prior_epoch
        FROM readings WINDOW w AS (ORDER BY at)
    ), bounded AS (SELECT at,MAX(prev,?2-1) prev FROM ticks WHERE n=1 AND prior_n=1 AND scope=?1 AND prior_scope=?1 AND prior_epoch=epoch AND at-prev BETWEEN 1 AND 90), calls AS ({calls})
    SELECT date(at,'unixepoch'),COUNT(*),SUM(raw),SUM(cli),COUNT(*)-COUNT(cli) FROM calls GROUP BY date(at,'unixepoch')");
    let mut query = db.prepare(&sql).map_err(|_| "local_schema_unavailable")?;
    let rows = query
        .query_map(params![scope, start, end], |r| {
            Ok((
                r.get::<_, String>(0)?,
                (
                    r.get::<_, i64>(1)?,
                    r.get::<_, f64>(2)?,
                    r.get::<_, Option<f64>>(3)?,
                    r.get::<_, i64>(4)?,
                ),
            ))
        })
        .map_err(|_| "local_read_failed")?;
    let local = rows
        .collect::<Result<BTreeMap<_, _>, _>>()
        .map_err(|_| "local_read_failed")?;
    Ok(json!(daily.into_iter().map(|(day,tokens)| {
        let verified = local.get(&day.to_string());
        json!({"serverDay":day.to_string(),"serverActivityTokens":tokens,"localObservedRaw":verified.map(|v|v.1),"localObservedCliUsed":verified.and_then(|v|v.2),"localResponses":verified.map(|v|v.0),"missingCacheResponses":verified.map(|v|v.3)})
    }).collect::<Vec<_>>()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daily_comparison_keeps_other_accounts_gaps_and_superseded_rows_out() {
        let path = std::env::temp_dir().join(format!(
            "qufu-native-{}.sqlite",
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        let db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE account_ticks(at INTEGER,scope TEXT,epoch INTEGER);
          CREATE TABLE usage(id TEXT,at INTEGER,noncached REAL,cached REAL,output REAL);
          CREATE TABLE usage_superseded(id TEXT);
          INSERT INTO account_ticks VALUES(100,'a',1),(110,'a',1),(120,'b',2),(130,'a',3),(500,'a',3);
          INSERT INTO usage VALUES('response:ok',105,2,10,5),('response:bad',106,2,10,5),('legacy:dup',107,2,10,5),('response:other',116,7,0,0),('response:gap',140,19,0,0);
          INSERT INTO usage_superseded VALUES('response:bad');").unwrap();
        drop(db);
        let native = json!({"scope":"a","observedAt":90000,"dailyUsageBuckets":[{"startDate":"1970-01-01","tokens":70},{"startDate":"1970-01-02","tokens":0}]});
        let rows = compare_days(&path, &native).unwrap();
        assert_eq!(rows[0]["localObservedRaw"], 17.0);
        assert_eq!(rows[0]["localObservedCliUsed"], 7.0);
        assert_eq!(rows[0]["localResponses"], 1);
        assert!(rows[1]["localObservedRaw"].is_null());
        assert_eq!(rows[1]["serverActivityTokens"], 0);
        let db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE response_evidence_v2(id TEXT PRIMARY KEY,at INTEGER,raw INTEGER,usage_json TEXT,model_source TEXT);
          CREATE TABLE usage_superseded_v2(id TEXT PRIMARY KEY);
          INSERT INTO response_evidence_v2 VALUES('response:ok',105,17,'{\"cache_missing\":false,\"cache\":10}','response'),('response:partial',107,50,'{\"cache_missing\":true,\"cache\":0}','record'),('response:conflict',105,999,'{}','conflict');").unwrap();
        drop(db);
        let replay = compare_days(&path, &native).unwrap();
        assert_eq!(replay[0]["localObservedRaw"], 67.0);
        assert_eq!(replay[0]["localObservedCliUsed"], 7.0);
        assert_eq!(replay[0]["missingCacheResponses"], 1);
        std::fs::remove_file(path).unwrap();
    }
}

pub fn report(db_path: &Path, thread: Option<&str>) -> Value {
    match crate::quota::native_usage(thread) {
        Ok(mut native) => {
            match compare_days(db_path, &native) {
                Ok(comparison) => native["localComparison"] = comparison,
                Err(reason) => native["localComparisonStatus"] = json!(reason),
            }
            native["comparisonBasis"] = json!("Local UTC dates and unique responses between consecutive same-account observations. Raw includes measured input and output. CLI Used covers responses with a measured cache split. The server does not specify day boundary or activity-token composition. Totals may have different scope.");
            native
        }
        Err(reason) => {
            json!({"status":reason,"summary":null,"dailyUsageBuckets":null,"threadUsage":null})
        }
    }
}
