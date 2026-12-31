//! Google's quota of requests per minute, as rows. Here and not in `main.rs`, so that its test needs no program of its own.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::XtaskError;

const GOOGLE_DIRECT_RPM_METRICS: &[&str] = &[
    "aiplatform.googleapis.com/generate_content_requests_per_minute_per_project_per_base_model",
    "aiplatform.googleapis.com/global_generate_content_requests_per_minute_per_project_per_base_model",
];

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RpmRow {
    pub model: String,
    pub location: String,
    pub effective_rpm: Option<String>,
    pub default_rpm: Option<String>,
    pub unit: Option<String>,
    pub source_metric: Option<String>,
    pub status: String,
}

pub fn flatten_google_rpm_rows(
    raw: &serde_json::Value,
    models: &[String],
) -> Result<Vec<RpmRow>, XtaskError> {
    let wanted = models
        .iter()
        .map(|model| (google_base_model(model), model.clone()))
        .collect::<BTreeMap<_, _>>();
    let mut rows = Vec::new();

    let metrics = raw.as_array().ok_or_else(|| {
        XtaskError::new("Expected gcloud quota output to be a JSON array of metrics")
    })?;
    for metric in metrics {
        let Some(limits) = metric
            .get("consumerQuotaLimits")
            .and_then(serde_json::Value::as_array)
        else {
            continue;
        };
        for limit in limits {
            let Some(source) = limit.get("metric").and_then(serde_json::Value::as_str) else {
                continue;
            };
            if !GOOGLE_DIRECT_RPM_METRICS.contains(&source) {
                continue;
            }
            let unit = limit
                .get("unit")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string);
            let Some(buckets) = limit
                .get("quotaBuckets")
                .and_then(serde_json::Value::as_array)
            else {
                continue;
            };
            for bucket in buckets {
                let Some(dims) = bucket
                    .get("dimensions")
                    .and_then(serde_json::Value::as_object)
                else {
                    continue;
                };
                let Some(base) = dims.get("base_model").and_then(serde_json::Value::as_str) else {
                    continue;
                };
                let Some(model) = wanted.get(base) else {
                    continue;
                };
                let location = dims
                    .get("region")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_else(|| {
                        if source.starts_with("aiplatform.googleapis.com/global_") {
                            "global"
                        } else {
                            "regional"
                        }
                    })
                    .to_string();
                rows.push(RpmRow {
                    model: model.clone(),
                    location,
                    effective_rpm: quota_limit(bucket, "effectiveLimit"),
                    default_rpm: quota_limit(bucket, "defaultLimit"),
                    unit: unit.clone(),
                    source_metric: Some(source.to_string()),
                    status: "fixed_rpm_row".to_string(),
                });
            }
        }
    }

    for model in models {
        if !rows.iter().any(|row| row.model == *model) {
            rows.push(RpmRow {
                model: model.clone(),
                location: "all".to_string(),
                effective_rpm: None,
                default_rpm: None,
                unit: None,
                source_metric: None,
                status: "no_fixed_rpm_row".to_string(),
            });
        }
    }

    rows.sort_by(|left, right| {
        left.model
            .cmp(&right.model)
            .then(left.location.cmp(&right.location))
            .then(left.status.cmp(&right.status))
    });
    Ok(rows)
}

fn google_base_model(model: &str) -> String {
    model
        .rsplit_once('/')
        .map(|(_, slug)| slug.to_string())
        .unwrap_or_else(|| model.to_string())
}

fn quota_limit(bucket: &serde_json::Value, key: &str) -> Option<String> {
    bucket
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn flatten_google_rpm_rows_matches_exact_base_model() {
        let raw = json!([
            {
                "consumerQuotaLimits": [{
                    "metric": "aiplatform.googleapis.com/generate_content_requests_per_minute_per_project_per_base_model",
                    "unit": "1/min/{project}/{region}/{base_model}",
                    "quotaBuckets": [
                        {
                            "dimensions": {
                                "base_model": "gemini-1.5-flash",
                                "region": "us-central1"
                            },
                            "defaultLimit": "5",
                            "effectiveLimit": "5"
                        },
                        {
                            "dimensions": {
                                "base_model": "gemini-2.5-flash-lite-tts",
                                "region": "us-central1"
                            },
                            "defaultLimit": "10",
                            "effectiveLimit": "10"
                        }
                    ]
                }]
            },
            {
                "consumerQuotaLimits": [{
                    "metric": "aiplatform.googleapis.com/global_generate_content_requests_per_minute_per_project_per_base_model",
                    "unit": "1/min/{project}/{base_model}",
                    "quotaBuckets": [{
                        "dimensions": {
                            "base_model": "gemini-2.5-flash"
                        },
                        "defaultLimit": "250",
                        "effectiveLimit": "250"
                    }]
                }]
            }
        ]);
        let models = vec![
            "google/gemini-2.5-flash".to_string(),
            "google/gemini-2.5-flash-lite".to_string(),
        ];

        let rows = flatten_google_rpm_rows(&raw, &models).expect("flatten rows");

        assert!(rows.iter().any(|row| {
            row.model == "google/gemini-2.5-flash"
                && row.location == "global"
                && row.effective_rpm.as_deref() == Some("250")
                && row.status == "fixed_rpm_row"
        }));
        assert!(rows.iter().any(|row| {
            row.model == "google/gemini-2.5-flash-lite"
                && row.location == "all"
                && row.effective_rpm.is_none()
                && row.status == "no_fixed_rpm_row"
        }));
        assert!(
            !rows
                .iter()
                .any(|row| row.model.contains("tts") || row.location == "us-central1"),
            "text model RPM report must not absorb TTS quota rows"
        );
    }
}
