#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]

#[allow(dead_code)]
mod common;
mod gauge;
mod nesting;

#[cfg(target_arch = "wasm32")]
mod component {
    wit_bindgen::generate!({ path: "wit", world: "command-plugin" });

    use craft::plugin::types::{FieldFailure, PluginError};
    use craft::plugin::{commands, forms, storage};
    use exports::craft::plugin::entry::Guest;
    use serde_json::{Value, json};

    use crate::common::{self, MeasuredBody, PlanError, Step};
    use crate::{gauge, nesting};

    struct Plugin;

    impl Guest for Plugin {
        fn execute(entry: String, params: String) -> Result<String, PluginError> {
            let params: Value =
                serde_json::from_str(&params).map_err(|e| invalid("params", e.to_string()))?;
            common::object(&params).map_err(from_plan)?;
            let result = match entry.as_str() {
                "flat-sheet-nest" => run_flat_sheet_nest(&params),
                "bounding-stock" => run_bounding_stock(&params),
                "part-bom-plaque" => run_part_bom_plaque(&params),
                "tolerance-gauge" => run_tolerance_gauge(&params),
                "edit-last" => run_edit_last(),
                other => Err(invalid("entry", format!("unknown entry: {other}"))),
            };
            if result.is_ok() && entry != "edit-last" {
                let _ = commands::run("view.fit", "{}");
                if !is_preview() {
                    let saved = json!({ "entry": entry, "params": params });
                    let _ = storage::put_blob(
                        "last_run.json",
                        saved.to_string().as_bytes(),
                        false,
                        false,
                    );
                }
            }
            result
        }
    }

    fn is_preview() -> bool {
        commands::run("plugin.preview", "{}")
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .and_then(|v| v.get("preview")?.as_bool())
            .unwrap_or(false)
    }

    fn run_edit_last() -> Result<String, PluginError> {
        let Ok(bytes) = storage::get_blob(None, "last_run.json", 0, 1_048_576) else {
            return Err(invalid(
                "edit-last",
                "no previous workflow tool run found in this design yet: run one first",
            ));
        };
        if bytes.is_empty() {
            return Err(invalid(
                "edit-last",
                "no previous workflow tool run found in this design yet: run one first",
            ));
        }
        let text = String::from_utf8(bytes)
            .map_err(|e| invalid("edit-last", format!("invalid stored UTF-8: {e}")))?;
        let saved: Value = serde_json::from_str(&text)
            .map_err(|e| invalid("edit-last", format!("invalid stored JSON: {e}")))?;
        let entry = saved
            .get("entry")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid("edit-last", "stored run has no entry name"))?;
        let params = saved.get("params").cloned().unwrap_or_else(|| json!({}));
        match forms::open(entry, &params.to_string()) {
            Ok(()) => Ok(json!({"opened": true, "entry": entry, "params": params}).to_string()),
            Err(_) => Ok(json!({
                "opened": false,
                "entry": entry,
                "params": params,
                "note": "Run Edit Last Workflow Tool interactively in SolidCraft to reopen the pre-filled dialog."
            })
            .to_string()),
        }
    }

    fn run_steps(steps: &[Step], mut names: Vec<String>) -> Result<Vec<String>, PluginError> {
        let mut sketches: Vec<Value> = Vec::new();
        for step in steps {
            let mut call = step.params.clone();
            common::resolve_sketch_refs(&mut call, &sketches).map_err(from_plan)?;
            if !step.creates
                && let Some(target) = names.get(step.part)
            {
                call["targets"] = json!([target]);
            }
            let reply = commands::run(step.command, &call.to_string())?;
            if step.command == common::SKETCH_CREATE {
                let id = common::sketch_id(&parse(&reply)?)
                    .ok_or_else(|| invalid("reply", "sketch.create gave no sketch id"))?;
                sketches.push(id);
            }
            if step.creates
                && let Some(slot) = names.get_mut(step.part)
            {
                *slot = created(&reply, slot);
            }
        }
        Ok(names)
    }

    fn measure_bodies() -> Result<Vec<MeasuredBody>, PluginError> {
        let measure = parse(&commands::run("inspect.measure", "{}")?)?;
        Ok(common::measured_bodies(&measure))
    }

    fn run_flat_sheet_nest(params: &Value) -> Result<String, PluginError> {
        let r = nesting::nest_request(params).map_err(from_plan)?;
        let bodies = measure_bodies()?;
        let placed = nesting::pack_parts(&bodies, &r).map_err(from_plan)?;
        let x0 = common::origin_x(&bodies);
        let (steps, initial, sheet_count, util) = nesting::nest_steps(&placed, &r, x0);
        let names = run_steps(&steps, initial)?;
        Ok(json!({
            "bodies": names,
            "sheet_count": sheet_count,
            "part_count": placed.len(),
            "utilization_pct": common::round(util),
        })
        .to_string())
    }

    fn run_bounding_stock(params: &Value) -> Result<String, PluginError> {
        let r = nesting::stock_request(params).map_err(from_plan)?;
        let bodies = measure_bodies()?;
        let (steps, initial, report) = nesting::stock_steps(&bodies, &r).map_err(from_plan)?;
        let names = run_steps(&steps, initial)?;
        Ok(json!({
            "bodies": names,
            "stock_envelopes": report,
        })
        .to_string())
    }

    fn run_part_bom_plaque(params: &Value) -> Result<String, PluginError> {
        let r = nesting::plaque_request(params).map_err(from_plan)?;
        let bodies = measure_bodies()?;
        let x0 = common::origin_x(&bodies);
        let (steps, bom) = nesting::plaque_steps(&bodies, &r, x0);
        let names = run_steps(&steps, vec!["Part Schedule Plaque".into()])?;
        Ok(json!({
            "body": names.first().map(String::as_str).unwrap_or(""),
            "schedule": bom,
        })
        .to_string())
    }

    fn run_tolerance_gauge(params: &Value) -> Result<String, PluginError> {
        let r = gauge::request(params).map_err(from_plan)?;
        let bodies = measure_bodies()?;
        let x0 = common::origin_x(&bodies);
        let names = run_steps(
            &gauge::steps(&r, x0),
            vec!["Clearance Gauge Block".into(), "Reference Pin".into()],
        )?;
        Ok(gauge::reply(&r, &names).to_string())
    }

    fn parse(reply: &str) -> Result<Value, PluginError> {
        serde_json::from_str(reply).map_err(|e| invalid("reply", e.to_string()))
    }

    fn created(reply: &str, default: &str) -> String {
        parse(reply)
            .ok()
            .and_then(|v| {
                v.get("created_bodies")
                    .and_then(Value::as_array)
                    .and_then(|a| a.first())
                    .and_then(Value::as_str)
                    .map(String::from)
            })
            .unwrap_or_else(|| default.to_string())
    }

    fn invalid(field: &str, reason: impl Into<String>) -> PluginError {
        PluginError::InvalidInput(FieldFailure {
            field: field.into(),
            reason: reason.into(),
        })
    }

    fn from_plan(err: PlanError) -> PluginError {
        match err {
            PlanError::Field { field, reason } => invalid(field, reason),
        }
    }

    export!(Plugin);
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::common::MeasuredBody;
    use crate::{gauge, nesting};

    fn sample_bodies() -> Vec<MeasuredBody> {
        vec![
            MeasuredBody {
                name: "Panel A".into(),
                min: [0.0, 0.0, 0.0],
                max: [400.0, 300.0, 18.0],
                volume_mm3: 2_160_000.0,
                mass_g: 2786.4,
            },
            MeasuredBody {
                name: "Panel B".into(),
                min: [0.0, 0.0, 0.0],
                max: [500.0, 200.0, 18.0],
                volume_mm3: 1_800_000.0,
                mass_g: 2322.0,
            },
        ]
    }

    #[test]
    fn flat_sheet_nest_packs_parts_and_computes_utilization() {
        let req = nesting::nest_request(&json!({})).unwrap();
        let placed = nesting::pack_parts(&sample_bodies(), &req).unwrap();
        let (steps, _, sheets, util) = nesting::nest_steps(&placed, &req, 600.0);
        assert_eq!(sheets, 1);
        assert_eq!(steps.len(), 3);
        assert!(util > 20.0);
    }

    #[test]
    fn flat_sheet_nest_rejects_oversized_part() {
        let req = nesting::nest_request(&json!({"sheet_length_mm": 200, "sheet_width_mm": 200})).unwrap();
        assert!(nesting::pack_parts(&sample_bodies(), &req).is_err());
    }

    #[test]
    fn bounding_stock_creates_envelopes_with_allowance() {
        let req = nesting::stock_request(&json!({"targets": ["Panel A"], "allowance_mm": 5.0})).unwrap();
        let (steps, names, report) = nesting::stock_steps(&sample_bodies(), &req).unwrap();
        assert_eq!(steps.len(), 1);
        assert_eq!(names, vec!["Stock - Panel A"]);
        assert_eq!(report[0]["stock_mm"], json!([410.0, 310.0, 28.0]));
    }

    #[test]
    fn part_bom_plaque_builds_summary_and_plaque_steps() {
        let req = nesting::plaque_request(&json!({})).unwrap();
        let (steps, bom) = nesting::plaque_steps(&sample_bodies(), &req, 600.0);
        assert_eq!(steps.len(), 9);
        assert_eq!(bom["part_count"], 2);
    }

    #[test]
    fn tolerance_gauge_builds_block_and_pin() {
        let req = gauge::request(&json!({"steps_count": 5})).unwrap();
        let steps = gauge::steps(&req, 0.0);
        // 1 block + 5 bores + 4 text extrude + 2 pin = 12
        assert_eq!(steps.len(), 12);
    }

    #[test]
    fn nest_request_rejects_huge_margin() {
        assert!(nesting::nest_request(&json!({"sheet_width_mm": 200, "margin_mm": 90})).is_err());
    }
}
