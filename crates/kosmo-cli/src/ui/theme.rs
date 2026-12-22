//! The look of the interface: fire, gold and night.

use kosmo_tui::{Attr, Border, BorderPattern, Color, Edges, Style, StyleSheet};

/// The colours a look is made of.
struct Palette {
    fire: u32,
    ember: u32,
    gold: u32,
    green: u32,
    red: u32,
    blue: u32,
    violet: u32,
    bright: u32,
    dim: u32,
    faint: u32,
    added: (u32, u32, u32),
    removed: (u32, u32, u32),
    raised: u32,
}

const DARK: Palette = Palette {
    fire: 0xff3c28,
    ember: 0xa03c30,
    gold: 0xffc850,
    green: 0x50dc64,
    red: 0xff5040,
    blue: 0x70a0d0,
    violet: 0xa078ff,
    bright: 0xf0f0f5,
    dim: 0x90909a,
    faint: 0x505058,
    added: (0x3ca050, 0x142d14, 0x1e5a1e),
    removed: (0xc85046, 0x370f0f, 0x6e1c1c),
    raised: 0x26262c,
};

const LIGHT: Palette = Palette {
    fire: 0xc4200e,
    ember: 0xb87468,
    gold: 0x8a5a00,
    green: 0x1a7f37,
    red: 0xcf222e,
    blue: 0x205f9e,
    violet: 0x6639ba,
    bright: 0x101014,
    dim: 0x62626a,
    faint: 0xb4b4bc,
    added: (0x1a7f37, 0xdafbe1, 0xa6f0b5),
    removed: (0xb02a30, 0xffebe9, 0xffc4be),
    raised: 0xececf0,
};

/// Whether text on this background has to be dark.
pub fn is_light(background: Color) -> bool {
    let (r, g, b) = background.to_rgb();
    f32::from(r) * 0.299 + f32::from(g) * 0.587 + f32::from(b) * 0.114 > 140.0
}

pub fn sheet(light: bool) -> StyleSheet {
    let p = if light { LIGHT } else { DARK };
    let fg = |hex| Style::new().fg(Color::hex(hex));
    let part = |sheet: StyleSheet, kind: &str, parts: &[(&str, Style)]| {
        parts.iter().fold(sheet, |sheet, (name, style)| sheet.rule(&format!("{kind}::{name}"), style.clone()))
    };
    let block = Edges::new(1, 2, 0, 2);
    let dialog = |hex| Border::all().pattern(BorderPattern::ROUNDED).color(Color::hex(hex));

    let sheet = StyleSheet::new()
        .rule(".you", fg(p.bright).bold().padding(block))
        .rule(".pending", fg(p.dim).italic().padding(Edges::new(0, 2, 0, 2)))
        .rule(".answer", Style::new().padding(block).max_columns(104))
        .wide_rule(150, ".answer", Style::new().padding(block).max_columns(124))
        .rule(".notice", fg(p.dim).padding(block))
        .rule(".warning", fg(p.red).padding(block))
        .rule(".divider", fg(p.faint).padding(block))
        .rule(".goal", fg(p.gold).padding(block))
        .rule(".title", fg(p.gold).bold())
        .rule(".hint", fg(p.dim))
        .rule(".toast", fg(p.bright).bg(Color::hex(p.raised)).padding(Edges::xy(2, 0)))
        .rule("bar", Style::new().bg(Color::hex(p.raised)).padding(Edges::xy(2, 0)))
        .rule("strip", Style::new().padding(Edges::new(1, 2, 0, 2)))
        .rule(".problem", fg(p.red))
        .rule(".dialog", Style::new().border(dialog(p.ember)).padding(Edges::xy(1, 0)))
        .rule("ask", Style::new().border(dialog(p.gold)).padding(Edges::xy(1, 0)))
        .rule("select::selected", fg(p.gold).bold())
        .rule("select::description", fg(p.dim))
        .rule("select::match", fg(p.fire))
        .rule("select::checked", fg(p.green))
        .rule("select::scroll", fg(p.dim))
        .rule("select::empty", fg(p.dim))
        .rule("input::placeholder", fg(p.dim))
        .rule("composer", Style::new().padding(Edges::new(1, 1, 0, 1)))
        .rule("tool", Style::new().padding(Edges::new(1, 2, 0, 2)))
        .rule(".tight", Style::new().padding(Edges::new(0, 2, 0, 2)))
        .rule("thought", Style::new().padding(Edges::new(1, 2, 0, 2)))
        .rule("crew", Style::new().padding(Edges::new(1, 2, 0, 2)))
        .rule("working", Style::new().padding(Edges::new(1, 2, 0, 2)))
        .rule("tasks", Style::new().padding(Edges::new(1, 2, 0, 2)))
        .rule("status", Style::new().padding(Edges::xy(2, 0)))
        .rule("dashboard", Style::new().border(dialog(p.ember)).padding(Edges::xy(1, 0)))
        .rule(".you::sign", fg(p.fire).bold())
        .rule(".pending::sign", fg(p.ember))
        .rule(".notice::sign", fg(p.violet))
        .rule(".divider::sign", fg(p.gold));

    let sheet = part(
        sheet,
        "composer",
        &[
            ("frame", fg(p.ember)),
            ("frame:focus", fg(p.fire)),
            ("cursor", Style::new().cursor(kosmo_tui::CursorShape::Block)),
            ("placeholder", fg(p.faint)),
            ("paste", fg(p.blue)),
            ("selected", fg(p.gold).bold()),
            ("description", fg(p.dim)),
            ("match", fg(p.fire)),
            ("scroll", fg(p.faint)),
            ("empty", fg(p.dim)),
        ],
    );
    let sheet = part(
        sheet,
        "markdown",
        &[
            ("heading", fg(p.gold).bold()),
            ("link", fg(p.blue).underline()),
            ("url", fg(p.dim)),
            ("code", fg(p.gold)),
            ("code-border", fg(p.faint)),
            ("quote-border", fg(p.blue)),
            ("rule", fg(p.faint)),
            ("bullet", fg(p.gold)),
            ("table-border", fg(p.faint)),
        ],
    );
    let mut sheet = sheet;
    for kind in ["markdown", "tool"] {
        sheet = part(
            sheet,
            kind,
            &[
                ("keyword", fg(p.violet)),
                ("string", fg(p.green)),
                ("number", fg(p.gold)),
                ("comment", fg(p.dim).italic()),
                ("function", fg(p.blue)),
                ("type", fg(p.gold)),
                ("inserted", fg(p.green)),
                ("deleted", fg(p.red)),
            ],
        );
    }
    // Everything the interface draws by itself shares these.
    for kind in ["tool", "thought", "crew", "working", "tasks", "status", "dashboard", "banner", "ask", "strip", "bar"]
    {
        sheet = part(
            sheet,
            kind,
            &[
                ("fire", fg(p.fire).bold()),
                ("ember", fg(p.ember)),
                ("gold", fg(p.gold)),
                ("green", fg(p.green)),
                ("red", fg(p.red)),
                ("blue", fg(p.blue)),
                ("violet", fg(p.violet)),
                ("bright", fg(p.bright).bold()),
                ("dim", fg(p.dim)),
                ("faint", fg(p.faint)),
                ("strike", fg(p.dim).attr(Attr::Strike, true)),
                ("raised", Style::new().bg(Color::hex(p.raised))),
                ("added", fg(p.added.0).bg(Color::hex(p.added.1))),
                ("added-strong", fg(p.added.0).bg(Color::hex(p.added.2))),
                ("removed", fg(p.removed.0).bg(Color::hex(p.removed.1))),
                ("removed-strong", fg(p.removed.0).bg(Color::hex(p.removed.2))),
            ],
        );
    }
    sheet
}

/// The sign of a tool, and what people call it.
pub fn tool(name: &str) -> (&'static str, &str) {
    match name {
        "file_read" => ("☽", "Read"),
        "file_write" => ("☉", "Write"),
        "file_edit" => ("♅", "Edit"),
        "apply_patch" => ("✎", "Patch"),
        "bash" => ("⌁", "Bash"),
        "shell_output" => ("↤", "Output"),
        "shell_stop" => ("✕", "Stop"),
        "grep" => ("⊛", "Search"),
        "glob" => ("✧", "Files"),
        "web_search" => ("⌕", "Web search"),
        "web_fetch" => ("☍", "Web page"),
        "tasks" => ("☰", "Tasks"),
        "ask_user" => ("☿", "Question"),
        "memory_save" => ("♄", "Remember"),
        "memory_search" => ("♄", "Memories"),
        "history" => ("♄", "History"),
        "goal_update" => ("◎", "Goal"),
        "agent" => ("◉", "Agents"),
        "agent_control" => ("◉", "Agent"),
        "report" => ("✦", "Report"),
        "mcp_find" => ("◈", "Tools"),
        "mcp_call" => ("◈", "Use"),
        name => ("◈", name),
    }
}
