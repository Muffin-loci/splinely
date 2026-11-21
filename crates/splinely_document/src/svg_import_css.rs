//! Source preparation of the SVG import: a guarded DOCTYPE gate (no external or
//! parameter entities, bounded expansion) and `<style>` sheets folded into inline
//! `style` attributes, so every later stage (text, preflight, usvg) sees plain
//! inline CSS. Simple subset: type, class, ID, universal and attribute selectors,
//! descendant/child/sibling combinators, `:first-child` (simplecss); at-rules
//! (`@import`, `@media`, `@font-face` …) are skipped and never fetch anything.
use crate::svg_convert::Ctx;
use crate::svg_import_report::ImportStatus;
use crate::DocumentError;
use roxmltree::{Document, Node as XNode};
use std::fmt::Write;

const SVG_NS: &str = "http://www.w3.org/2000/svg";
/// At most this many entity declarations / bytes per value / estimated expansion.
const ENTITIES: usize = 64;
const ENTITY_VALUE: usize = 4096;
const ENTITY_EXPANSION: usize = 8 * 1024 * 1024;
/// Stylesheet text and rule count.
const CSS_BYTES: usize = 512 * 1024;
const CSS_RULES: usize = 4096;

/// Whether the source has a DOCTYPE that may be parsed. Entities must be plain
/// internal text (no `%`, no `SYSTEM`/`PUBLIC`, no references in values).
pub(crate) fn dtd_allowed(source: &str, ctx: &mut Ctx) -> Result<bool, DocumentError> {
    let Some(start) = source.find("<!DOCTYPE") else {
        return Ok(false);
    };
    // The DOCTYPE ends at the first '>' after its internal subset (if any).
    let rest = &source[start..];
    let end = match (rest.find('['), rest.find('>')) {
        (Some(open), Some(gt)) if open < gt => rest[open..]
            .find("]")
            .and_then(|close| rest[open + close..].find('>').map(|g| open + close + g))
            .ok_or_else(|| {
                ctx.reject("svg-malformed", "svg", None, None, "unterminated DOCTYPE")
            })?,
        (_, Some(gt)) => gt,
        _ => return Err(ctx.reject("svg-malformed", "svg", None, None, "unterminated DOCTYPE")),
    };
    let dtd = &rest[..end];
    let mut count = 0;
    let mut longest = 0;
    for decl in dtd.split("<!ENTITY").skip(1) {
        count += 1;
        let body = decl.split('>').next().unwrap_or("");
        let refuse = |ctx: &mut Ctx, why: &str| {
            Err(ctx.reject(
                "dtd-entity",
                "svg",
                None,
                None,
                format!(
                    "DOCTYPE entity refused ({why}); only short internal text entities are allowed"
                ),
            ))
        };
        let trimmed = body.trim_start();
        if trimmed.starts_with('%') {
            return refuse(ctx, "parameter entity");
        }
        if body.contains("SYSTEM") || body.contains("PUBLIC") {
            return refuse(ctx, "external entity");
        }
        let value = body
            .split_once(['"', '\''])
            .map(|(_, v)| v.trim_end().trim_end_matches(['"', '\'']))
            .unwrap_or("");
        if value.contains(['&', '%', '<']) {
            return refuse(ctx, "entity value with references or markup");
        }
        if value.len() > ENTITY_VALUE {
            return refuse(ctx, "entity value too long");
        }
        longest = longest.max(value.len());
    }
    if count > ENTITIES {
        return Err(ctx.reject(
            "limit-entities",
            "svg",
            None,
            None,
            format!("at most {ENTITIES} DOCTYPE entities"),
        ));
    }
    let references = source.matches('&').count();
    if references.saturating_mul(longest) > ENTITY_EXPANSION {
        return Err(ctx.reject(
            "limit-entities",
            "svg",
            None,
            None,
            format!("DOCTYPE entities could expand beyond {ENTITY_EXPANSION} bytes"),
        ));
    }
    ctx.report.push(
        ImportStatus::Dropped,
        "doctype",
        "svg",
        None,
        None,
        if count > 0 {
            "DOCTYPE: internal text entities were expanded; the declaration itself is not kept"
        } else {
            "DOCTYPE declaration has no effect and was ignored"
        },
    );
    Ok(true)
}

#[derive(Clone, Copy)]
struct El<'a, 'i>(XNode<'a, 'i>);

impl simplecss::Element for El<'_, '_> {
    fn parent_element(&self) -> Option<Self> {
        self.0.parent_element().map(El)
    }
    fn prev_sibling_element(&self) -> Option<Self> {
        self.0.prev_sibling_element().map(El)
    }
    fn has_local_name(&self, name: &str) -> bool {
        self.0.tag_name().name() == name
    }
    fn attribute_matches(
        &self,
        local_name: &str,
        operator: simplecss::AttributeOperator<'_>,
    ) -> bool {
        match self.0.attribute(local_name) {
            Some(v) => operator.matches(v),
            None => false,
        }
    }
    fn pseudo_class_matches(&self, class: simplecss::PseudoClass<'_>) -> bool {
        match class {
            simplecss::PseudoClass::FirstChild => self.0.prev_sibling_element().is_none(),
            _ => false,
        }
    }
}

fn escape_attr(v: &str) -> String {
    v.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('"', "&quot;")
}

/// Fold `<style>` sheets into inline `style` attributes. Returns the rewritten
/// source, or `None` when there is no stylesheet.
pub(crate) fn inline_stylesheets(
    xml: &Document,
    source: &str,
    ctx: &mut Ctx,
) -> Result<Option<String>, DocumentError> {
    let styles: Vec<XNode> = xml
        .descendants()
        .filter(|n| {
            n.is_element()
                && n.tag_name().name() == "style"
                && n.tag_name().namespace() == Some(SVG_NS)
        })
        .collect();
    if styles.is_empty() {
        return Ok(None);
    }
    let mut text = String::new();
    for s in &styles {
        if s.attribute("type")
            .is_some_and(|t| !t.is_empty() && t != "text/css")
        {
            ctx.report.push(
                ImportStatus::Dropped,
                "css-stylesheet-type",
                "style",
                s.attribute("id"),
                Some("type"),
                "stylesheet of a non-CSS type was ignored",
            );
            continue;
        }
        for t in s.descendants().filter(|n| n.is_text()) {
            text.push_str(t.text().unwrap_or(""));
        }
        text.push('\n');
    }
    if text.len() > CSS_BYTES {
        return Err(ctx.reject(
            "limit-css",
            "style",
            None,
            None,
            format!("stylesheets are limited to {CSS_BYTES} bytes"),
        ));
    }
    if text.contains("@import") {
        ctx.report.push(
            ImportStatus::Dropped,
            "css-import",
            "style",
            None,
            None,
            "@import was skipped (nothing is fetched)",
        );
    }
    let sheet = simplecss::StyleSheet::parse(&text);
    if sheet.rules.len() > CSS_RULES {
        return Err(ctx.reject(
            "limit-css",
            "style",
            None,
            None,
            format!("stylesheets are limited to {CSS_RULES} rules"),
        ));
    }
    let mut important = false;
    let mut applied = 0usize;
    let mut edits: Vec<(std::ops::Range<usize>, String)> = vec![];
    for el in xml.descendants().filter(|n| n.is_element()) {
        if el.tag_name().namespace() != Some(SVG_NS) || el.tag_name().name() == "style" {
            continue;
        }
        let mut decls = String::new();
        // Rules are sorted by specificity (document order within equal specificity).
        for rule in sheet.rules.iter().filter(|r| r.selector.matches(&El(el))) {
            for d in &rule.declarations {
                important |= d.important;
                let _ = write!(decls, "{}:{};", d.name, d.value);
            }
        }
        if decls.is_empty() {
            continue;
        }
        applied += 1;
        // Inline style wins over sheet rules: append it last.
        let start = el.range().start;
        let tag_end = source[start + 1..]
            .find(|c: char| c.is_whitespace() || c == '/' || c == '>')
            .map_or(start + 1, |i| start + 1 + i);
        if let Some(attr) = el
            .attributes()
            .find(|a| a.name() == "style" && a.namespace().is_none())
        {
            let _ = write!(decls, "{}", attr.value());
            edits.push((attr.range(), format!("style=\"{}\"", escape_attr(&decls))));
        } else {
            edits.push((
                tag_end..tag_end,
                format!(" style=\"{}\"", escape_attr(&decls)),
            ));
        }
    }
    for s in &styles {
        edits.push((s.range(), String::new()));
    }
    edits.sort_by_key(|(r, _)| r.start);
    let mut out = String::with_capacity(source.len() + 1024);
    let mut at = 0;
    for (range, replacement) in edits {
        if range.start < at {
            continue;
        }
        out.push_str(&source[at..range.start]);
        out.push_str(&replacement);
        at = range.end;
    }
    out.push_str(&source[at..]);
    ctx.report.push(
        ImportStatus::Imported,
        "css-stylesheet",
        "style",
        None,
        None,
        format!(
            "{} stylesheet rules folded into inline styles of {applied} elements",
            sheet.rules.len()
        ),
    );
    if important {
        ctx.report.push(
            ImportStatus::Approximated,
            "css-important",
            "style",
            None,
            None,
            "!important is ignored: inline styles still win over stylesheet rules",
        );
    }
    Ok(Some(out))
}
