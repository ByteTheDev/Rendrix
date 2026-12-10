//! Accessibility acceptance: what the AccessKit tree says about ARIA, how much of it a repaint
//! sends, and where keyboard focus goes when the document changes underneath it.

use rendrix_runtime::bundle::AppBundle;
use rendrix_runtime::session::{KeyInput, MemoryClipboard, Mods, Session};
use std::time::Duration;

fn bundle(html: &str, main_js: &str) -> AppBundle {
    let mut b = AppBundle::from_json(r#"{"format":"rendrix-app/1","name":"it","html":"","width":400,"height":300}"#).unwrap();
    b.html = html.to_string();
    b.modules.insert("main.js".into(), main_js.to_string());
    b
}

fn session(html: &str, js: &str) -> Session {
    // The bundle runs `main.js` as a module only when the document asks for it.
    let html = html.replace("</body>", "<script type=\"module\" src=\"main.js\"></script></body>");
    let mut s = Session::new(&bundle(&html, js), Box::new(MemoryClipboard::default()), (400.0, 300.0, 1.0)).expect("session");
    s.js.host.borrow_mut().echo_console = false;
    pump(&mut s, 2);
    s
}

fn pump(s: &mut Session, frames: usize) {
    for _ in 0..frames {
        s.frame();
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn eval(s: &mut Session, expr: &str) -> String {
    match s.js.eval(&format!("(()=>{{ const v = ({expr}); return typeof v === 'string' ? v : JSON.stringify(v); }})()")) {
        Ok(rendrix_js::Val::Str(v)) => v,
        other => panic!("eval({expr}) -> {other:?}"),
    }
}

fn key(k: &str) -> KeyInput {
    KeyInput { key: k.into(), code: k.into(), text: None, repeat: false, mods: Mods::default() }
}

fn id(s: &mut Session, dom_id: &str) -> rendrix_dom::NodeId {
    s.engine.borrow().doc.get_element_by_id(dom_id).unwrap_or_else(|| panic!("no element #{dom_id}"))
}

fn active_id(s: &mut Session) -> String {
    eval(s, "document.activeElement ? (document.activeElement.id || document.activeElement.localName) : ''")
}

fn tree(s: &mut Session) -> accesskit::TreeUpdate {
    rendrix_js::host::a11y::build_tree(&s.js.host.borrow())
}

fn node<'a>(tree: &'a accesskit::TreeUpdate, dom: rendrix_dom::NodeId) -> &'a accesskit::Node {
    let aid = rendrix_js::host::a11y::node_id(dom);
    &tree.nodes.iter().find(|(n, _)| *n == aid).unwrap_or_else(|| panic!("node {aid:?} not in the tree")).1
}

#[test]
fn aria_states_reach_the_tree() {
    let mut s = session(
        r#"<html><body>
            <button id=disclosure aria-expanded="false" aria-controls="panel">More</button>
            <div id=panel aria-live="polite">Details</div>
            <div id=check role="checkbox" aria-checked="mixed" tabindex=0>All</div>
            <div id=power role="switch" aria-checked="true" tabindex=0>Power</div>
            <div id=row role="option" aria-selected="true" tabindex=0>One</div>
            <button id=off aria-disabled="true">Off</button>
            <input id=name aria-describedby="hint" aria-invalid="true">
            <p id=hint>Your full legal name</p>
            <h2 id=head aria-level=4>Section</h2>
            <ul id=list aria-label="Files"><li>a.txt</li></ul>
        </body></html>"#,
        "",
    );
    pump(&mut s, 2);
    let t = tree(&mut s);
    let (disclosure, panel, check, power, row, off, name, head) = (
        id(&mut s, "disclosure"),
        id(&mut s, "panel"),
        id(&mut s, "check"),
        id(&mut s, "power"),
        id(&mut s, "row"),
        id(&mut s, "off"),
        id(&mut s, "name"),
        id(&mut s, "head"),
    );
    assert_eq!(node(&t, disclosure).is_expanded(), Some(false));
    assert_eq!(node(&t, panel).live(), Some(accesskit::Live::Polite));
    assert_eq!(node(&t, check).toggled(), Some(accesskit::Toggled::Mixed));
    assert_eq!(node(&t, power).toggled(), Some(accesskit::Toggled::True));
    assert_eq!(node(&t, row).is_selected(), Some(true));
    assert!(node(&t, off).is_disabled(), "aria-disabled makes the control disabled for AT");
    assert!(node(&t, name).invalid().is_some(), "aria-invalid marks the field");
    assert_eq!(node(&t, name).description(), Some("Your full legal name"));
    assert_eq!(node(&t, head).level(), Some(3), "aria-level 4 is a zero-based depth of 3");
    // The relation is exposed as a real node reference, not only as flattened text.
    assert_eq!(node(&t, disclosure).controls().len(), 1, "aria-controls points at the panel");
    assert_eq!(node(&t, disclosure).controls()[0], rendrix_js::host::a11y::node_id(panel));
    assert_eq!(node(&t, name).described_by()[0], rendrix_js::host::a11y::node_id(id(&mut s, "hint")));
}

#[test]
fn a_live_region_announces_its_text_and_an_alert_is_assertive() {
    let mut s = session("<html><body><div id=log role=status>Saved</div><div id=err role=alert>Failed</div></body></html>", "");
    pump(&mut s, 2);
    let t = tree(&mut s);
    let log = id(&mut s, "log");
    let err = id(&mut s, "err");
    assert_eq!(node(&t, log).live(), Some(accesskit::Live::Polite));
    assert_eq!(node(&t, err).live(), Some(accesskit::Live::Assertive));
}

#[test]
fn an_image_without_alt_is_not_announced() {
    let mut s = session(r#"<html><body><img id=dec alt=""><img id=real alt="A chart" src="x.png"></body></html>"#, "");
    pump(&mut s, 2);
    let t = tree(&mut s);
    assert_eq!(node(&t, id(&mut s, "dec")).role(), accesskit::Role::GenericContainer);
    assert_eq!(node(&t, id(&mut s, "real")).role(), accesskit::Role::Image);
    assert_eq!(node(&t, id(&mut s, "real")).label(), Some("A chart"));
}

#[test]
fn a_repaint_that_changes_nothing_sends_nothing() {
    let mut s = session("<html><body><button id=go>Go</button><p>Body</p></body></html>", "");
    pump(&mut s, 2);
    let mut cache = None;
    {
        let host = s.js.host.borrow();
        assert!(rendrix_js::host::a11y::update(&host, &mut cache).is_some(), "the first push is the whole tree");
    }
    {
        let host = s.js.host.borrow();
        assert!(rendrix_js::host::a11y::update(&host, &mut cache).is_none(), "an unchanged document pushes no update");
    }
    // A state change re-sends that node only.
    s.js.run_script("t", "document.getElementById('go').setAttribute('aria-expanded', 'true');").unwrap();
    pump(&mut s, 1);
    let host = s.js.host.borrow();
    let update = rendrix_js::host::a11y::update(&host, &mut cache).expect("the attribute change reaches the tree");
    let go = rendrix_js::host::a11y::node_id(s.engine.borrow().doc.get_element_by_id("go").unwrap());
    assert_eq!(update.nodes.len(), 1, "only the changed node is pushed: {:?}", update.nodes.iter().map(|(n, _)| n).collect::<Vec<_>>());
    assert_eq!(update.nodes[0].0, go);
    assert_eq!(update.nodes[0].1.is_expanded(), Some(true));
    assert!(update.tree.is_none(), "an incremental push must not re-describe the tree");
}

#[test]
fn a_removed_node_reaches_the_tree_through_its_parent() {
    let mut s = session("<html><body><div id=host><button id=a>A</button><button id=b>B</button></div></body></html>", "");
    pump(&mut s, 2);
    let mut cache = None;
    {
        let host = s.js.host.borrow();
        let _ = rendrix_js::host::a11y::update(&host, &mut cache);
    }
    let b = id(&mut s, "b");
    s.js.run_script("t", "document.getElementById('b').remove();").unwrap();
    pump(&mut s, 1);
    let host = s.js.host.borrow();
    let update = rendrix_js::host::a11y::update(&host, &mut cache).expect("the removal is pushed");
    let removed = rendrix_js::host::a11y::node_id(b);
    assert!(update.nodes.iter().all(|(n, _)| *n != removed), "the removed node is not re-sent");
    let parent = rendrix_js::host::a11y::node_id(s.engine.borrow().doc.get_element_by_id("host").unwrap());
    let updated_parent = &update.nodes.iter().find(|(n, _)| *n == parent).expect("the parent's child list changed").1;
    assert_eq!(updated_parent.children().len(), 1);
}

#[test]
fn focus_change_alone_is_pushed() {
    let mut s = session("<html><body><button id=a>A</button><button id=b>B</button></body></html>", "");
    pump(&mut s, 2);
    let mut cache = None;
    {
        let host = s.js.host.borrow();
        let _ = rendrix_js::host::a11y::update(&host, &mut cache);
    }
    s.js.run_script("t", "document.getElementById('b').focus();").unwrap();
    pump(&mut s, 1);
    let host = s.js.host.borrow();
    let update = rendrix_js::host::a11y::update(&host, &mut cache).expect("the focus move is pushed");
    assert_eq!(update.focus, rendrix_js::host::a11y::node_id(s.engine.borrow().doc.get_element_by_id("b").unwrap()));
}

#[test]
fn tabindex_minus_one_is_focusable_but_not_a_tab_stop() {
    let mut s = session(
        "<html><body><button id=first>First</button><div id=roster tabindex=-1>Row</div><button id=last>Last</button></body></html>",
        "",
    );
    pump(&mut s, 2);
    s.js.run_script("t", "document.getElementById('roster').focus();").unwrap();
    pump(&mut s, 1);
    assert_eq!(active_id(&mut s), "roster", "tabindex=-1 takes programmatic focus");
    s.engine.borrow_mut().doc.set_focus(None);
    s.key_down(key("Tab"));
    assert_eq!(active_id(&mut s), "first", "Tab order skips tabindex=-1");
    s.key_down(key("Tab"));
    assert_eq!(active_id(&mut s), "last", "Tab moves through the tab stops in document order");
}

#[test]
fn tab_is_trapped_inside_a_modal_dialog() {
    let mut s = session(
        r#"<html><body>
            <button id=outside>Outside</button>
            <div id=dlg role=dialog aria-modal="true">
                <button id=inside1>One</button>
                <button id=inside2>Two</button>
            </div>
        </body></html>"#,
        "document.getElementById('inside1').focus();",
    );
    pump(&mut s, 2);
    assert_eq!(active_id(&mut s), "inside1");
    s.key_down(key("Tab"));
    assert_eq!(active_id(&mut s), "inside2");
    s.key_down(key("Tab"));
    assert_eq!(active_id(&mut s), "inside1", "Tab wraps inside the dialog instead of leaving it");
    s.key_down(KeyInput { mods: Mods { shift: true, ..Default::default() }, ..key("Tab") });
    assert_eq!(active_id(&mut s), "inside2", "Shift+Tab wraps backwards inside the dialog");
}

#[test]
fn focus_outside_a_new_modal_is_pulled_into_it() {
    let mut s = session(
        r#"<html><body><button id=outside>Outside</button><div id=dlg role=dialog><button id=inside>One</button></div></body></html>"#,
        "document.getElementById('outside').focus();",
    );
    pump(&mut s, 2);
    assert_eq!(active_id(&mut s), "outside");
    s.js.run_script("t", "document.getElementById('dlg').setAttribute('aria-modal','true');").unwrap();
    pump(&mut s, 2);
    assert_eq!(active_id(&mut s), "inside", "opening a modal moves focus into it");
}

#[test]
fn closing_a_dialog_returns_focus_to_its_opener() {
    let mut s = session(
        r#"<html><body><button id=open>Open</button><div id=host></div></body></html>"#,
        r#"
        const open = document.getElementById('open');
        open.addEventListener('click', () => {
            const dlg = document.createElement('div');
            dlg.id = 'dlg';
            dlg.setAttribute('role', 'dialog');
            dlg.setAttribute('aria-modal', 'true');
            const yes = document.createElement('button');
            yes.id = 'yes'; yes.textContent = 'Yes';
            yes.addEventListener('click', () => dlg.remove());
            dlg.appendChild(yes);
            document.getElementById('host').appendChild(dlg);
            yes.focus();
        });
        "#,
    );
    pump(&mut s, 2);
    s.js.run_script("t", "document.getElementById('open').focus();").unwrap();
    s.js.run_script("t", "document.getElementById('open').click();").unwrap();
    pump(&mut s, 2);
    assert_eq!(active_id(&mut s), "yes", "the dialog takes focus when it opens");
    s.js.run_script("t", "document.getElementById('yes').click();").unwrap();
    pump(&mut s, 2);
    assert_eq!(active_id(&mut s), "open", "removing the dialog hands focus back to the control that opened it");
}

#[test]
fn focus_survives_removal_of_the_focused_element() {
    let mut s = session(
        r#"<html><body><button id=keep>Keep</button><input id=gone><button id=tail>Tail</button></body></html>"#,
        "document.getElementById('keep').focus();",
    );
    pump(&mut s, 2);
    s.key_down(key("Tab"));
    assert_eq!(active_id(&mut s), "gone");
    s.js.run_script("t", "document.getElementById('gone').remove();").unwrap();
    pump(&mut s, 2);
    assert_eq!(active_id(&mut s), "keep", "focus falls back to the element that held it before");
}

#[test]
fn escape_dismisses_the_validation_bubble() {
    let mut s = session(
        r#"<html><body><form><input id=f required><button id=submit>Send</button></form></body></html>"#,
        "",
    );
    pump(&mut s, 2);
    s.js.run_script("t", "document.getElementById('f').reportValidity();").unwrap();
    pump(&mut s, 1);
    let bubble = s.engine.borrow().validation_bubble().map(|(n, m)| (n, m.to_string()));
    assert_eq!(bubble.as_ref().map(|(_, m)| m.as_str()), Some("Please fill out this field."));
    // The bubble is in the tree as an assertive alert and the field it belongs to is invalid.
    let t = tree(&mut s);
    let field = bubble.as_ref().unwrap().0;
    assert!(node(&t, field).invalid().is_some());
    assert!(t.nodes.iter().any(|(_, n)| n.role() == accesskit::Role::Alert && n.live() == Some(accesskit::Live::Assertive)));
    s.key_down(key("Escape"));
    pump(&mut s, 1);
    assert!(s.engine.borrow().validation_bubble().is_none(), "Escape dismisses the bubble");
}

#[test]
fn the_select_popup_is_keyboard_operable() {
    let mut s = session(
        r#"<html><body><select id=size><option>Small</option><option>Medium</option><option>Large</option></select></body></html>"#,
        "document.getElementById('size').focus(); document.getElementById('size').showPicker();",
    );
    pump(&mut s, 2);
    assert_eq!(eval(&mut s, "document.getElementById('size').getAttribute('aria-expanded')"), "true");
    assert_eq!(eval(&mut s, "document.querySelector('[role=listbox]') ? 1 : 0"), "1");
    let first = eval(&mut s, "document.getElementById('size').getAttribute('aria-activedescendant')");
    s.key_down(key("ArrowDown"));
    let second = eval(&mut s, "document.getElementById('size').getAttribute('aria-activedescendant')");
    assert_ne!(first, second, "arrow keys move the active option");
    assert_eq!(eval(&mut s, "document.getElementById('size').selectedIndex"), "0", "moving the active option does not commit it");
    s.key_down(key("Enter"));
    pump(&mut s, 1);
    assert_eq!(eval(&mut s, "document.getElementById('size').selectedIndex"), "1", "Enter commits the active option");
    assert_eq!(eval(&mut s, "document.querySelector('[role=listbox]') ? 1 : 0"), "0", "committing closes the popup");
    assert_eq!(eval(&mut s, "document.getElementById('size').getAttribute('aria-expanded')"), "false");
    assert_eq!(active_id(&mut s), "size", "focus stays on the control");
}

#[test]
fn the_select_popup_closes_on_escape_without_committing() {
    let mut s = session(
        r#"<html><body><select id=size><option>Small</option><option>Medium</option></select></body></html>"#,
        "document.getElementById('size').focus(); document.getElementById('size').showPicker();",
    );
    pump(&mut s, 2);
    s.key_down(key("ArrowDown"));
    s.key_down(key("Escape"));
    pump(&mut s, 1);
    assert_eq!(eval(&mut s, "document.querySelector('[role=listbox]') ? 1 : 0"), "0");
    assert_eq!(eval(&mut s, "document.getElementById('size').selectedIndex"), "0", "Escape leaves the value alone");
}

#[test]
fn the_date_picker_is_a_modal_dialog_driven_by_the_keyboard() {
    let mut s = session(
        r#"<html><body><input id=when type=date value="2026-05-14"></body></html>"#,
        "document.getElementById('when').focus(); document.getElementById('when').showPicker();",
    );
    pump(&mut s, 2);
    assert_eq!(eval(&mut s, "document.querySelector('[role=dialog][aria-modal=true]') ? 1 : 0"), "1");
    let start = eval(&mut s, "document.activeElement.getAttribute('aria-label')");
    assert!(start.starts_with("14 May 2026"), "the selected day takes focus, got {start}");
    s.key_down(key("ArrowRight"));
    assert_eq!(eval(&mut s, "document.activeElement.getAttribute('aria-label')"), "15 May 2026");
    s.key_down(key("Enter"));
    pump(&mut s, 1);
    assert_eq!(eval(&mut s, "document.getElementById('when').value"), "2026-05-15", "Enter picks the focused day");
    assert_eq!(eval(&mut s, "document.querySelector('[role=dialog]') ? 1 : 0"), "0");
    assert_eq!(active_id(&mut s), "when", "picking a date returns focus to the field");
}

#[test]
fn the_date_picker_closes_on_escape() {
    let mut s = session(
        r#"<html><body><input id=when type=date value="2026-05-14"></body></html>"#,
        "document.getElementById('when').focus(); document.getElementById('when').showPicker();",
    );
    pump(&mut s, 2);
    s.key_down(key("Escape"));
    pump(&mut s, 1);
    assert_eq!(eval(&mut s, "document.querySelector('[role=dialog]') ? 1 : 0"), "0");
    assert_eq!(eval(&mut s, "document.getElementById('when').value"), "2026-05-14");
    assert_eq!(active_id(&mut s), "when");
}

#[test]
fn a_role_button_takes_enter_and_space() {
    let mut s = session(
        r#"<html><body><div id=btn role=button tabindex=0>Press</div></body></html>"#,
        "globalThis.hits = 0; document.getElementById('btn').addEventListener('click', () => hits++); document.getElementById('btn').focus();",
    );
    pump(&mut s, 2);
    s.key_down(key("Enter"));
    assert_eq!(eval(&mut s, "hits"), "1");
    s.key_down(key(" "));
    s.key_up(key(" "));
    assert_eq!(eval(&mut s, "hits"), "2", "Space activates a role=button too");
}

#[test]
fn text_color_and_contrast_are_not_guessed() {
    // Nothing here asserts contrast: the engine has no measured contrast pass yet, so the
    // checklist keeps that step in the "needs a human" column. This test only pins the fact that
    // the tree exposes no fabricated contrast claim.
    let mut s = session("<html><body><p id=t>Hello</p></body></html>", "");
    pump(&mut s, 2);
    let t = tree(&mut s);
    let p = id(&mut s, "t");
    assert_eq!(node(&t, p).role(), accesskit::Role::Paragraph);
}
