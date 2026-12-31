use serde_json::{Value, json};

use crate::common::{
    MeasuredBody, NO_BODY, PlanError, Step, block_step, field, finish_sketch_step, number,
    origin_x, round, selection_bodies, string_opt, xy_sketch_step,
};

#[derive(Debug, Clone, PartialEq)]
pub struct NestRequest {
    pub sheet_length_mm: f64,
    pub sheet_width_mm: f64,
    pub kerf_mm: f64,
    pub margin_mm: f64,
    pub sheet_gap_mm: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StockRequest {
    pub targets: Vec<String>,
    pub allowance_mm: f64,
    pub offset_x_mm: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlaqueRequest {
    pub title: String,
    pub plaque_width_mm: f64,
    pub thickness_mm: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlacedPart {
    pub name: String,
    pub sheet: usize,
    pub x: f64,
    pub y: f64,
    pub length: f64,
    pub width: f64,
    pub thickness: f64,
}

pub fn nest_request(params: &Value) -> Result<NestRequest, PlanError> {
    let sheet_length_mm = number(params, "sheet_length_mm", 1200.0, (200.0, 3000.0))?;
    let sheet_width_mm = number(params, "sheet_width_mm", 600.0, (200.0, 2000.0))?;
    let kerf_mm = number(params, "kerf_mm", 4.0, (0.0, 15.0))?;
    let margin_mm = number(params, "margin_mm", 10.0, (0.0, 50.0))?;
    let sheet_gap_mm = number(params, "sheet_gap_mm", 60.0, (20.0, 200.0))?;

    if 2.0 * margin_mm + 40.0 > sheet_length_mm.min(sheet_width_mm) {
        return Err(field(
            "margin_mm",
            "sheet margin leaves too little usable nesting area",
        ));
    }

    Ok(NestRequest {
        sheet_length_mm,
        sheet_width_mm,
        kerf_mm,
        margin_mm,
        sheet_gap_mm,
    })
}

pub fn pack_parts(bodies: &[MeasuredBody], r: &NestRequest) -> Result<Vec<PlacedPart>, PlanError> {
    if bodies.is_empty() {
        return Err(field(
            "design",
            "no bodies found in the design to nest onto sheets",
        ));
    }

    let usable_l = r.sheet_length_mm - 2.0 * r.margin_mm;
    let usable_w = r.sheet_width_mm - 2.0 * r.margin_mm;

    let mut items: Vec<(String, f64, f64, f64)> = bodies
        .iter()
        .map(|b| {
            let mut dims = b.size();
            dims.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            // dims[0] = thickness, dims[1] = width, dims[2] = length
            (b.name.clone(), dims[2].max(1.0), dims[1].max(1.0), dims[0].max(0.5))
        })
        .collect();

    // Sort tallest (width) first, then longest
    items.sort_by(|a, b| {
        b.2.partial_cmp(&a.2)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal))
    });

    let mut placed = Vec::new();
    let mut sheet = 0_usize;
    let mut cur_x = r.margin_mm;
    let mut cur_y = r.margin_mm;
    let mut row_h = 0.0_f64;

    for (name, mut l, mut w, t) in items {
        // Rotate 90 deg if it helps fit on sheet
        if (l > usable_l || w > usable_w) && w <= usable_l && l <= usable_w {
            std::mem::swap(&mut l, &mut w);
        }
        if l > usable_l || w > usable_w {
            return Err(field(
                "sheet_length_mm",
                format!("part '{name}' ({l:.1} x {w:.1} mm) exceeds usable sheet size"),
            ));
        }
        if cur_x + l > r.sheet_length_mm - r.margin_mm + 1e-6 {
            cur_x = r.margin_mm;
            cur_y += row_h + r.kerf_mm;
            row_h = 0.0;
        }
        if cur_y + w > r.sheet_width_mm - r.margin_mm + 1e-6 {
            sheet += 1;
            cur_x = r.margin_mm;
            cur_y = r.margin_mm;
            row_h = 0.0;
        }
        placed.push(PlacedPart {
            name,
            sheet,
            x: cur_x,
            y: cur_y,
            length: l,
            width: w,
            thickness: t,
        });
        cur_x += l + r.kerf_mm;
        row_h = row_h.max(w);
    }

    Ok(placed)
}

pub fn nest_steps(
    placed: &[PlacedPart],
    r: &NestRequest,
    x0: f64,
) -> (Vec<Step>, Vec<String>, usize, f64) {
    let sheet_count = placed.iter().map(|p| p.sheet + 1).max().unwrap_or(1);
    let mut steps = Vec::new();
    let mut names = Vec::new();
    let mut part_idx = 0_usize;

    for s in 0..sheet_count {
        let sx = x0 + (s as f64) * (r.sheet_length_mm + r.sheet_gap_mm);
        let sheet_name = format!("Nest Sheet {}", s + 1);
        steps.push(block_step(
            part_idx,
            true,
            &sheet_name,
            [sx, 0.0, 0.0],
            [sx + r.sheet_length_mm, r.sheet_width_mm, 1.0],
            "new",
        ));
        names.push(sheet_name);
        part_idx += 1;
    }

    let mut used_area = 0.0_f64;
    for p in placed {
        let sx = x0 + (p.sheet as f64) * (r.sheet_length_mm + r.sheet_gap_mm);
        let pname = format!("Nest - {}", p.name);
        steps.push(block_step(
            part_idx,
            true,
            &pname,
            [sx + p.x, p.y, 1.0],
            [sx + p.x + p.length, p.y + p.width, 1.0 + p.thickness],
            "new",
        ));
        names.push(pname);
        part_idx += 1;
        used_area += p.length * p.width;
    }

    let total_area = (sheet_count as f64) * r.sheet_length_mm * r.sheet_width_mm;
    let util = if total_area > 0.0 {
        (used_area / total_area) * 100.0
    } else {
        0.0
    };

    (steps, names, sheet_count, util)
}

pub fn stock_request(params: &Value) -> Result<StockRequest, PlanError> {
    let targets = selection_bodies(params, "targets")?;
    let allowance_mm = number(params, "allowance_mm", 2.0, (0.0, 25.0))?;
    let offset_x_mm = number(params, "offset_x_mm", 40.0, (0.0, 500.0))?;
    Ok(StockRequest {
        targets,
        allowance_mm,
        offset_x_mm,
    })
}

pub type StockPlan = (Vec<Step>, Vec<String>, Vec<Value>);

pub fn stock_steps(
    bodies: &[MeasuredBody],
    r: &StockRequest,
) -> Result<StockPlan, PlanError> {
    let mut steps = Vec::new();
    let mut names = Vec::new();
    let mut report = Vec::new();
    let base_x = origin_x(bodies) + r.offset_x_mm;
    let mut cur_x = base_x;

    for (idx, target) in r.targets.iter().enumerate() {
        let b = bodies
            .iter()
            .find(|m| m.name == *target)
            .ok_or_else(|| field("targets", format!("body '{target}' was not found")))?;
        let s = b.size();
        let sx = s[0] + 2.0 * r.allowance_mm;
        let sy = s[1] + 2.0 * r.allowance_mm;
        let sz = s[2] + 2.0 * r.allowance_mm;
        let stock_name = format!("Stock - {}", b.name);
        steps.push(block_step(
            idx,
            true,
            &stock_name,
            [cur_x, 0.0, 0.0],
            [cur_x + sx, sy, sz],
            "new",
        ));
        names.push(stock_name);
        let stock_vol = sx * sy * sz;
        let util = if stock_vol > 0.0 {
            (b.volume_mm3 / stock_vol) * 100.0
        } else {
            0.0
        };
        report.push(json!({
            "part": b.name,
            "stock_mm": [round(sx), round(sy), round(sz)],
            "part_volume_mm3": round(b.volume_mm3),
            "stock_volume_mm3": round(stock_vol),
            "utilization_pct": round(util),
        }));
        cur_x += sx + 20.0;
    }

    Ok((steps, names, report))
}

pub fn plaque_request(params: &Value) -> Result<PlaqueRequest, PlanError> {
    let title = string_opt(params, "title", "PART SCHEDULE", 32)?;
    let plaque_width_mm = number(params, "plaque_width_mm", 160.0, (80.0, 300.0))?;
    let thickness_mm = number(params, "thickness_mm", 3.0, (2.0, 10.0))?;
    Ok(PlaqueRequest {
        title,
        plaque_width_mm,
        thickness_mm,
    })
}

pub fn plaque_steps(
    bodies: &[MeasuredBody],
    r: &PlaqueRequest,
    x0: f64,
) -> (Vec<Step>, Value) {
    let height_mm = (40.0 + (bodies.len().min(8) as f64) * 8.0).clamp(50.0, 140.0);
    let mut steps = vec![block_step(
        0,
        true,
        "Part Schedule Plaque",
        [x0, 0.0, 0.0],
        [x0 + r.plaque_width_mm, height_mm, r.thickness_mm],
        "new",
    )];

    let header = if r.title.trim().is_empty() {
        "PART SCHEDULE"
    } else {
        r.title.trim()
    };
    steps.extend([
        xy_sketch_step([x0, 0.0, r.thickness_mm]),
        Step {
            command: "sketch.text",
            params: json!({
                "text": header,
                "at": [round(r.plaque_width_mm / 2.0), round(height_mm * 0.65)],
                "align": "center",
                "vertical_align": "middle",
                "height": 8.0,
            }),
            part: NO_BODY,
            creates: false,
        },
        finish_sketch_step(),
        Step {
            command: "solid.extrude",
            params: json!({
                "sketch": "$sketch:0",
                "distance": 0.8,
                "operation": "join",
            }),
            part: 0,
            creates: false,
        },
        xy_sketch_step([x0, 0.0, r.thickness_mm]),
        Step {
            command: "sketch.text",
            params: json!({
                "text": format!("{} PARTS", bodies.len()),
                "at": [round(r.plaque_width_mm / 2.0), round(height_mm * 0.32)],
                "align": "center",
                "vertical_align": "middle",
                "height": 6.5,
            }),
            part: NO_BODY,
            creates: false,
        },
        finish_sketch_step(),
        Step {
            command: "solid.extrude",
            params: json!({
                "sketch": "$sketch:1",
                "distance": 0.8,
                "operation": "join",
            }),
            part: 0,
            creates: false,
        },
    ]);

    let total_vol: f64 = bodies.iter().map(|b| b.volume_mm3).sum();
    let total_mass: f64 = bodies.iter().map(|b| b.mass_g).sum();
    let rows: Vec<Value> = bodies
        .iter()
        .map(|b| {
            let s = b.size();
            json!({
                "name": b.name,
                "size_mm": [round(s[0]), round(s[1]), round(s[2])],
                "volume_mm3": round(b.volume_mm3),
                "mass_g": round(b.mass_g),
            })
        })
        .collect();

    let bom = json!({
        "title": header,
        "part_count": bodies.len(),
        "total_volume_mm3": round(total_vol),
        "total_mass_g": round(total_mass),
        "parts": rows,
    });

    (steps, bom)
}
