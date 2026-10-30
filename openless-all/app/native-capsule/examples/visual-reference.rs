//! Export the real painter's geometry for visual review, without a window or microphone.
#[path = "../src/borderless.rs"]
mod borderless;
#[path = "../src/pointer_region.rs"]
mod pointer_region;
use eframe::egui::{self, vec2, Color32, Rect, Shape};
use openless_capsule::{CapsulePopupState, Frame};
fn color(c: Color32) -> String {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    format!("rgba({r},{g},{b},{})", a as f32 / 255.0)
}
fn shapes(phase: &str, hover: bool) -> String {
    let ctx = egui::Context::default();
    let mut capsule = borderless::BorderlessCapsule::default();
    let frame = Frame {
        session_id: "visual-review".into(),
        sequence: 1,
        state: CapsulePopupState {
            phase: phase.into(),
            audio_level: Some(0.09),
            ..Default::default()
        },
        transcript: String::new(),
        show_transcript: false,
        transcript_font_size: 15.0,
        labels: Default::default(),
        theme: Default::default(),
        leaving: false,
        bounds: None,
        interactive: true,
    };
    let out = openless_capsule::run_pass(
        &ctx,
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(460.0, 158.0))),
            events: if hover {
                vec![egui::Event::PointerMoved(egui::pos2(230.0, 120.0))]
            } else {
                vec![]
            },
            ..Default::default()
        },
        |ui| {
            capsule.show(ui, &frame, false, true);
        },
    );
    let mut svg = String::new();
    for clipped in out.shapes {
        match clipped.shape {
            Shape::Rect(r)=> {
                svg+=&format!("<rect x='{}' y='{}' width='{}' height='{}' rx='{}' fill='{}'/>",r.rect.left(),r.rect.top(),r.rect.width(),r.rect.height(),r.corner_radius.nw,color(r.fill));
                if r.stroke.width>0.0 {let x=r.rect.shrink(r.stroke.width/2.0);svg+=&format!("<rect x='{}' y='{}' width='{}' height='{}' rx='{}' fill='none' stroke='{}' stroke-width='{}'/>",x.left(),x.top(),x.width(),x.height(),r.corner_radius.nw as f32-r.stroke.width/2.0,color(r.stroke.color),r.stroke.width);}
            },
            Shape::Circle(c)=>svg+=&format!("<circle cx='{}' cy='{}' r='{}' fill='{}' stroke='{}' stroke-width='{}'/>",c.center.x,c.center.y,c.radius,color(c.fill),color(c.stroke.color),c.stroke.width),
            Shape::LineSegment{points,stroke}=>svg+=&format!("<path d='M{} {} L{} {}' fill='none' stroke='{}' stroke-width='{}' stroke-linecap='round'/>",points[0].x,points[0].y,points[1].x,points[1].y,color(stroke.color),stroke.width),
            Shape::Path(p)=> {if !p.points.is_empty(){let points=p.points.iter().map(|v|format!("{},{}",v.x,v.y)).collect::<Vec<_>>().join(" ");svg+=&format!("<polyline points='{points}' fill='none' stroke='{}' stroke-width='{}' stroke-linecap='round' stroke-linejoin='round'/>",color(match p.stroke.color {egui::epaint::ColorMode::Solid(c)=>c,_=>Color32::TRANSPARENT}),p.stroke.width);}},
            _=>{}
        }
    }
    svg
}
fn main() {
    let mut svg=String::from("<svg xmlns='http://www.w3.org/2000/svg' width='940' height='600' viewBox='0 0 940 600'><defs><linearGradient id='bg' x2='1' y2='1'><stop stop-color='#dce8e8'/><stop offset='.5' stop-color='#eee2d7'/><stop offset='1' stop-color='#e1e5e3'/></linearGradient></defs><rect width='940' height='600' rx='20' fill='#f6f4f0'/><g font-family='-apple-system,BlinkMacSystemFont,sans-serif'><text x='40' y='50' font-size='21' fill='#242322'>Speak More · 按参考图重做</text><text x='40' y='78' font-size='13' fill='#777470'>同一套原生绘制几何，以下放大 2 倍展示</text>");
    for (i, (label, phase, hover)) in [
        ("录音 · 默认", "recording", false),
        ("录音 · 鼠标移入", "recording", true),
        ("整理 · 累计进度", "polishing", false),
    ]
    .iter()
    .enumerate()
    {
        let y = 150 + i * 155;
        svg+=&format!("<rect x='30' y='{}' width='880' height='130' rx='16' fill='url(#bg)'/><text x='52' y='{}' font-size='15' fill='#595651'>{label}</text><g transform='translate(620,{}) scale(2) translate(-230,-120)'>{}</g>",y-40,y+29,y+25,shapes(phase,*hover));
    }
    svg += "</g></svg>";
    let path = std::env::args().nth(1).expect("output SVG path");
    std::fs::write(path, svg).unwrap();
}
