//! The user-agent stylesheet: default presentation for HTML elements.

/// Appended on Android/iOS, where the surface extends under status bars, notches and home
/// indicators: keep documents clear of them by default. `html { padding: 0 }` opts into
/// edge-to-edge, after which `env(safe-area-inset-*)` is the author's to apply.
pub const MOBILE_USER_AGENT_CSS: &str = r#"
html { box-sizing: border-box; padding: env(safe-area-inset-top, 0px) env(safe-area-inset-right, 0px) env(safe-area-inset-bottom, 0px) env(safe-area-inset-left, 0px); }
"#;

pub const USER_AGENT_CSS: &str = r#"
html, body, div, section, article, aside, header, footer, main, nav, p, h1, h2, h3, h4, h5, h6,
ul, ol, dl, dt, dd, li, form, fieldset, legend, figure, figcaption, blockquote, pre, hr, address,
details, summary, menu, dialog { display: block; }
table { display: table; }
caption { display: table-caption; }
colgroup { display: table-column-group; }
col { display: table-column; }
thead { display: table-header-group; }
tbody { display: table-row-group; }
tfoot { display: table-footer-group; }
tr { display: table-row; }
td, th { display: table-cell; }
head, script, style, title, meta, link, template, noscript, datalist, base, option, optgroup { display: none; }
html { color: light-dark(#000, #e8e8e8); font-size: 16px; }
body { margin: 8px; }
h1 { font-size: 2em; margin: 0.67em 0; font-weight: 700; }
h2 { font-size: 1.5em; margin: 0.83em 0; font-weight: 700; }
h3 { font-size: 1.17em; margin: 1em 0; font-weight: 700; }
h4 { margin: 1.33em 0; font-weight: 700; }
h5 { font-size: 0.83em; margin: 1.67em 0; font-weight: 700; }
h6 { font-size: 0.67em; margin: 2.33em 0; font-weight: 700; }
p, blockquote, figure, dl { margin: 1em 0; }
blockquote { margin: 1em 40px; }
ul, ol, menu { margin: 1em 0; padding-left: 40px; }
dd { margin-left: 40px; }
fieldset { margin: 0 2px; padding: 0.35em 0.75em 0.625em; border: 2px groove light-dark(#c0c0c0, #555); }
b, strong { font-weight: 700; }
i, em, cite, var, dfn { font-style: italic; }
u, ins { text-decoration: underline; }
s, strike, del { text-decoration: line-through; }
small { font-size: smaller; }
a { color: light-dark(#0000ee, #9db8ff); text-decoration: underline; cursor: pointer; }
code, kbd, samp, pre, tt { font-family: monospace; }
pre { white-space: pre; margin: 1em 0; }
hr { height: 0; margin: 0.5em 0; border-top: 1px solid #9a9a9a; }
img, canvas, svg, video { display: inline-block; }
button { display: inline-block; padding: 1px 6px; font-family: system-ui, sans-serif; font-size: 13.3333px; color: light-dark(#000, #fff);
         background-color: light-dark(#efefef, #6b6b6b); border: 1px solid light-dark(#767676, #858585); border-radius: 3px; text-align: center; cursor: default; }
button:hover { background-color: light-dark(#e5e5e5, #7b7b7b); border-color: light-dark(#4f4f4f, #a0a0a0); }
button:active { background-color: light-dark(#d0d0d0, #8b8b8b); border-color: light-dark(#767676, #858585); }
button:disabled { color: light-dark(#888, #8a8a8a); background-color: light-dark(#f5f5f5, #474747); border-color: light-dark(#c4c4c4, #555); }
input, textarea, select { display: inline-block; width: 12.5em; min-height: 1.5em; padding: 1px 2px; font-family: system-ui, sans-serif; font-size: 13.3333px;
         color: light-dark(#000, #fff); background-color: light-dark(#fff, #3b3b3b); border: 1px solid light-dark(#767676, #858585); border-radius: 2px; cursor: text; }
input:focus, textarea:focus, select:focus { outline: 2px solid AccentColor; }
input:disabled, textarea:disabled, select:disabled { color: light-dark(#888, #8a8a8a); background-color: light-dark(#f0f0f0, #2e2e2e); border-color: light-dark(#c4c4c4, #555); }
input[type="checkbox"], input[type="radio"] { width: 13px; height: 13px; padding: 0; margin: 3px 3px 3px 4px; }
input[type="checkbox"]:checked, input[type="radio"]:checked { background-color: AccentColor; border-color: AccentColor; }
input[type="button"], input[type="submit"] { text-align: center; cursor: default; background-color: light-dark(#efefef, #6b6b6b); }
textarea { white-space: pre-wrap; font-family: monospace; height: 4.5em; resize: both; }
select { width: auto; min-width: 6em; padding-right: 1.4em; }
input[type="button"], input[type="submit"], input[type="reset"] { width: auto; }
input[type="checkbox"], input[type="radio"] { min-height: 0; }
input[type="radio"] { border-radius: 50%; }
input[type="range"], input[type="range"]:disabled { width: auto; height: auto; inline-size: 129px; block-size: 16px; min-height: 0; padding: 0; margin: 2px; border: 0; background-color: transparent; cursor: default; }
ul, menu { list-style-type: disc; }
ol { list-style-type: decimal; }
ul ul, ol ul, menu ul, ul menu { list-style-type: circle; }
ul ul ul, ul ol ul, ol ul ul, ol ol ul { list-style-type: square; }
label { cursor: default; }
[dir="rtl" i] { direction: rtl; }
[dir="ltr" i] { direction: ltr; }
[hidden] { display: none; }
"#;
