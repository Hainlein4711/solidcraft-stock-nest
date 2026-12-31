use serde_json::{Value, json};

use crate::common::{
    NO_BODY, OVERRUN, PlanError, Step, block_step, cylinder_step, finish_sketch_step, integer,
    number, round, xy_sketch_step,
};

#[derive(Debug, Clone, PartialEq)]
pub struct GaugeRequest {
    pub nominal_mm: f64,
    pub min_clearance_mm: f64,
    pub step_mm: f64,
    pub steps_count: u32,
    pub thickness_mm: f64,
}

pub fn request(params: &Value) -> Result<GaugeRequest, PlanError> {
    let nominal_mm = number(params, "nominal_mm", 8.0, (4.0, 20.0))?;
    let min_clearance_mm = number(params, "min_clearance_mm", 0.05, (0.0, 0.4))?;
    let step_mm = number(params, "step_mm", 0.05, (0.05, 0.2))?;
    let steps_count = integer(params, "steps_count", 5, (3, 8))?;
    let thickness_mm = number(params, "thickness_mm", 6.0, (3.0, 12.0))?;

    Ok(GaugeRequest {
        nominal_mm,
        min_clearance_mm,
        step_mm,
        steps_count,
        thickness_mm,
    })
}

pub fn steps(r: &GaugeRequest, x0: f64) -> Vec<Step> {
    let pitch = r.nominal_mm + 8.0;
    let block_l = 12.0 + f64::from(r.steps_count) * pitch;
    let block_w = r.nominal_mm + 24.0;

    let mut out = vec![block_step(
        0,
        true,
        "Clearance Gauge Block",
        [x0, 0.0, 0.0],
        [x0 + block_l, block_w, r.thickness_mm],
        "new",
    )];

    for i in 0..r.steps_count {
        let dia = r.nominal_mm + r.min_clearance_mm + f64::from(i) * r.step_mm;
        let hx = x0 + 6.0 + (f64::from(i) + 0.5) * pitch;
        out.push(cylinder_step(
            0,
            false,
            "",
            [hx, block_w * 0.42, -OVERRUN],
            dia,
            r.thickness_mm + 2.0 * OVERRUN,
            "cut",
        ));
    }

    out.extend([
        xy_sketch_step([x0, 0.0, r.thickness_mm]),
        Step {
            command: "sketch.text",
            params: json!({
                "text": "FIT TEST",
                "at": [round(block_l / 2.0), round(block_w * 0.82)],
                "align": "center",
                "vertical_align": "middle",
                "height": 4.5,
            }),
            part: NO_BODY,
            creates: false,
        },
        finish_sketch_step(),
        Step {
            command: "solid.extrude",
            params: json!({
                "sketch": "$sketch:0",
                "distance": 0.6,
                "operation": "join",
            }),
            part: 0,
            creates: false,
        },
        // Reference Pin (part 1)
        cylinder_step(
            1,
            true,
            "Reference Pin",
            [x0 + block_l / 2.0, block_w + r.nominal_mm + 12.0, 0.0],
            r.nominal_mm + 6.0,
            5.0,
            "new",
        ),
        cylinder_step(
            1,
            false,
            "",
            [x0 + block_l / 2.0, block_w + r.nominal_mm + 12.0, 4.9],
            r.nominal_mm,
            r.thickness_mm + 6.0,
            "join",
        ),
    ]);

    out
}

pub fn reply(r: &GaugeRequest, names: &[String]) -> Value {
    let diameters: Vec<f64> = (0..r.steps_count)
        .map(|i| round(r.nominal_mm + r.min_clearance_mm + f64::from(i) * r.step_mm))
        .collect();
    json!({
        "bodies": names,
        "nominal_mm": round(r.nominal_mm),
        "bore_diameters_mm": diameters,
    })
}
