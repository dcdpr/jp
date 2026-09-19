use super::extract_source;

#[test]
fn source_digits_are_not_mistaken_for_line_numbers() {
    // rustdoc puts line numbers in anchors, directly before source text.
    let html = r#"<pre class="rust"><code><a href=#1 id=1 data-nosnippet>1</a><span class="kw">pub fn </span>answer() -&gt; <a href="../../primitive.u32.html">u32</a> {
<a href=#2 id=2 data-nosnippet>2</a><span class="number">42</span>
<a href=#3 id=3 data-nosnippet>3</a>}
<a href=#4 id=4 data-nosnippet>4</a>
<a href=#5 id=5 data-nosnippet>5</a><span class="kw">const </span>TEXT: &amp;str = <span class="string">"first
<a href=#6 id=6 data-nosnippet>6</a>123 literal digits
<a href=#7 id=7 data-nosnippet>7</a>last"</span>;
</code></pre>"#;

    assert_eq!(
        extract_source(html),
        "pub fn answer() -> u32 {\n42\n}\n\nconst TEXT: &str = \"first\n123 literal \
         digits\nlast\";\n",
    );
}

#[test]
fn numbered_source_preserves_indentation_and_links() {
    let html = r#"<pre class="rust"><code><a href=#1 id=1 data-nosnippet>1</a><span class="kw">fn </span>main() {
<a href=#2 id=2 data-nosnippet>2</a>    <a href="fn.run.html">run</a>();
<a href=#3 id=3 data-nosnippet>3</a>}
</code></pre>"#;

    assert_eq!(extract_source(html), "fn main() {\n    run();\n}\n");
}
