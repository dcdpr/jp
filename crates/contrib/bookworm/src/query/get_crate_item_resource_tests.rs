use std::fs;

use camino_tempfile::tempdir;
use url::Url;

use super::read_item;
use crate::docs::Item;

#[test]
fn item_uri_fragment_selects_the_method_instead_of_its_type() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("example")).unwrap();
    fs::write(
        root.join("example/struct.Widget.html"),
        r#"<section id="main-content">
<pre class="rust item-decl">pub struct Widget;</pre>
<div class="docblock"><p>A widget.</p></div>
<div class="impl-items">
<details class="toggle method-toggle">
<summary><section class="method" id="method.run"><h4>pub fn run(&amp;self)</h4></section></summary>
<div class="docblock"><p>Run the widget.</p></div>
</details>
</div>
</section>"#,
    )
    .unwrap();
    let mut uri = Url::parse("crate://example/1.0.0/items/example/struct.Widget.html").unwrap();

    assert_eq!(read_item(&uri, root.as_std_path()).unwrap(), Item {
        path: "Widget".into(),
        kind: "Struct".into(),
        type_info: Some("pub struct Widget;".into()),
        documentation: Some("A widget.".into()),
        src_path: None,
    });

    uri.set_fragment(Some("method.run"));
    assert_eq!(read_item(&uri, root.as_std_path()).unwrap(), Item {
        path: "Widget::run".into(),
        kind: "Method".into(),
        type_info: Some("pub fn run(&self)".into()),
        documentation: Some("Run the widget.".into()),
        src_path: None,
    });
}
