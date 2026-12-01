use comedy_is_art::core::fountain::*;
use std::time::Instant;

fn kinds(src: &str) -> Vec<ElementKind> {
    parse(src).iter().map(|e| e.kind).collect()
}

#[test]
fn element_types() {
    use ElementKind::*;
    let src = "Title: Test\nAuthor: Me\n\nINT. KITCHEN - DAY\n\nMaud sighs.\n\nMAUD\n(quietly)\nHello there.\nSecond line.\n\nCUT TO:\n\n[[CUE: Lights up]]\n[[a note]]\n===\n";
    assert_eq!(
        kinds(src),
        vec![
            Scene,
            Action,
            Character,
            Parenthetical,
            Dialogue,
            Transition,
            Cue,
            Action
        ]
    );
    let els = parse(src);
    assert_eq!(els[4].text, "Hello there. Second line.");
    assert_eq!(els[6].cue_number, Some(1));
    assert_eq!(els[6].text, "Lights up");
}

#[test]
fn scene_prefixes() {
    for s in ["INT. A", "ext. a", "EST. A", "INT./EXT. A", "I/E. A"] {
        assert_eq!(kinds(s), vec![ElementKind::Scene], "{s}");
    }
}

#[test]
fn forced_markers() {
    use ElementKind::*;
    assert_eq!(kinds(".the attic"), vec![Scene]);
    assert_eq!(parse(".the attic")[0].text, "the attic");
    assert_eq!(kinds("x\n\n@Maud\nHi"), vec![Action, Character, Dialogue]);
    assert_eq!(kinds("> fade out"), vec![Transition]);
    assert_eq!(kinds("!MAUD\nHi"), vec![Action, Action]);
    assert_eq!(parse("!MAUD")[0].text, "MAUD");
}

#[test]
fn parts_normalise_and_typos() {
    let src = "Maud\nHi\n\nMAUD\nYo\n\nMAUD (CONT'D)\nAgain\n\nSTEWARD\nSir\n\nSTEWRAD\nSir?\n\nINT. ROOM\n\nNO ONE\n";
    assert_eq!(parts(src), vec!["MAUD", "STEWARD", "STEWRAD"]);
}

#[test]
fn dialogue_excludes_unspoken() {
    let src = "INT. ROOM\n\nAction here.\n\nMAUD\n(beat)\nOne\ntwo\n\nCUT TO:\n\n[[CUE: x]]\n\nBOB\nHey\n";
    let d = dialogue(src);
    assert_eq!(
        d,
        vec![
            Line {
                part: "MAUD".into(),
                text: "One two".into()
            },
            Line {
                part: "BOB".into(),
                text: "Hey".into()
            },
        ]
    );
}

#[test]
fn cue_numbering_and_render() {
    let els = parse("[[CUE: a]]\n\n[[CUE: b]]");
    let on = render_html(&els, RenderOpts { cues: true });
    assert!(on.contains("Cue 1</b>a") && on.contains("Cue 2</b>b"));
    assert!(!render_html(&els, RenderOpts { cues: false }).contains("Cue"));
    let r = render_html(&parse("INT. X\n\nMAUD\nHi"), RenderOpts::default());
    for c in ["scene", "who", "speech"] {
        assert!(r.contains(&format!("class=\"{c}\"")));
    }
}

#[test]
fn escapes_html() {
    let r = render_html(
        &parse("<script>alert(1)</script> & \"x\""),
        RenderOpts::default(),
    );
    assert!(!r.contains("<script>"));
    assert!(r.contains("&lt;script&gt;") && r.contains("&amp;"));
}

fn long_script() -> String {
    let mut s = String::new();
    for i in 0..60 {
        s.push_str(&format!("INT. ROOM {i}\n\nSome action that goes on for a while to wrap around.\n\nMAUD\nA line of dialogue that is fairly long and wraps over several lines.\n\n"));
    }
    s
}

#[test]
fn pagination_stable_and_keeps_label_with_line() {
    let els = parse(&long_script());
    let a = paginate(&els);
    assert_eq!(a, paginate(&els));
    assert!(a.len() > 1);
    assert_eq!(page_count(&els), a.len());
    for (i, p) in a.iter().enumerate() {
        assert_eq!(p.number as usize, i + 1);
        if let Some(last) = p.elements.last() {
            assert_ne!(last.kind, ElementKind::Character);
        }
    }
    assert_eq!(a.iter().map(|p| p.elements.len()).sum::<usize>(), els.len());
    assert_eq!(page_count(&[]), 1);
}

#[test]
fn page_break_forces_new_page() {
    assert_eq!(page_count(&parse("A\n\n===\n\nB")), 2);
}

#[test]
fn large_body_is_fast() {
    let mut s = long_script();
    while s.len() < 100_000 {
        s.push_str(&long_script());
    }
    s.truncate(100_000);
    let t = Instant::now();
    let els = parse(&s);
    assert!(!els.is_empty());
    assert!(t.elapsed().as_millis() < 50, "{:?}", t.elapsed());
}
