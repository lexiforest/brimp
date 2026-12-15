---
title: CSS, SVG and geometry
description: Inspect computed styles, measure element boxes and edit SVG in the Rust engine.
---

The Rust engine applies a CSS cascade and measures block and inline boxes.
Use `getComputedStyle(element)` to inspect styles and
`element.getBoundingClientRect()` to read the border box. For layouts that
depend on flexbox or grid, [select WebKit](/guides/automation/#choose-an-engine).

| Surface | Behavior |
| --- | --- |
| Inline declarations and stylesheets | Parsed values, rule editing, serialization and DOM ownership |
| Additional CSS property names | Some are local placeholders and do not serialize into CSS |
| Computed style and layout | Author rules, inline styles, media queries and basic box layout |
| SVG | DOM nodes, attributes and selected interface shapes; no SVG renderer |
| Core Typed OM and geometry | Value arithmetic and inline edits, not document measurements |

## Stylesheets and declarations

Inline styles and stylesheet declarations share the Lexbor parser. Unsupported
rules may be discarded.

<details>
<summary>Detailed behavior and edge cases</summary>

Core CSS support covers inline declarations and non-rendering stylesheets parsed
by Lexbor. CSSStyleSheet provides live cssRules, insertRule/deleteRule,
replace/replaceSync, and rule ownership. Style rules and media/supports groups
support editing and serialization; declaration values use the same Lexbor-backed
CSSStyleDeclaration as inline styles. Style elements own sheets; link elements
load sheets through Fetch and restrict cross-origin rule access. Document and
ShadowRoot expose styleSheets and mutable adoptedStyleSheets collections, with
constructed-sheet and owner-document checks.

This is not complete CSS grammar coverage: @import loading, namespace rule editing,
keyframes, layers, full font-face descriptors and media-condition normalization are
not implemented. Core Typed OM provides
inline value objects and attributeStyleMap operations.

Animation timelines and painting are unsupported. SVG elements participate
in the DOM with the limited interfaces described below.
The full SVG interface hierarchy, XML parsing and XMLSerializer remain unsupported.

CSS style properties use one shared surface generated from the saved Safari
inventory and the vendored Lexbor property registry. The 90 inventoried properties
supported by Lexbor retain parsed declaration values, style-attribute updates,
serialization and cloning. Another 443 names are explicit legacy placeholders:
they start as empty strings and store assigned JavaScript values on the style
object. Those values do not enter cssText, getPropertyValue, length, serialized
stylesheet rules or cloned DOM attributes; CSS.supports continues to report parser support.
The 42 inventoried names absent in Safari remain absent on a fresh style object.
Computed style and box layout are separate from this declaration surface: the
cascade reads author rules, `@media` groups and inline declarations, and layout
places block and inline content with shaped text. Regenerate the name table
with `node scripts/coverage/css-properties.mjs` after changing the reference
inventory or vendored property registry.

CSS.registerProperty is a legacy callable placeholder returning undefined; it
does not register syntax, inheritance or initial values. CSS.supports/escape and
CSSStyleDeclaration mutation continue to use the existing selector/declaration
primitives. Numeric CSS factories and rectangle arithmetic are available in the
core Typed OM and geometry APIs, without document measurement or rendering.

</details>

## Geometry and UI methods

`document.elementFromPoint(x, y)` and `document.elementsFromPoint(x, y)`
use the same [element boxes](/web-platform/dom/#element-geometry) as
[pointer input](/guides/automation/#click-a-point-in-the-viewport).
Coordinates are relative to the viewport. The Rust engine skips shadow trees
during layout and does not simulate scrolling.

Geometry objects support points, rectangles, quads and affine 2D matrices.
Typed OM supports unit values and inline `attributeStyleMap` edits, with
no general compound-unit algebra.

<details>
<summary>Detailed behavior and edge cases</summary>

Core Element and Document expose legacy callable placeholders for scrolling,
animation, fullscreen, picture-in-picture exit, pointer capture/lock,
and document editing commands. They return undefined without changing DOM or UI
state, dispatching events, or providing promises, animations or geometry results.
The deprecated document captureEvents, releaseEvents and clear methods are also
no-ops. These contracts support scripts that discard the results; they do not
provide browser rendering or interactive editing. 

Element client and scroll dimensions use measured boxes when available.
`clientTop` and `clientLeft` return zero.
scrollTop/scrollLeft retain assigned finite numbers locally, without scrolling,
clamping to layout bounds or emitting events. computedStyleMap returns undefined;
the core attributeStyleMap still edits real inline declarations.
HTMLElement.isContentEditable follows contenteditable ancestors and the document
designMode flag, without implementing an editor. nonce is ordinary attribute
reflection, without CSP nonce hiding. outerText reads the existing raw innerText
fallback and replaces its element with text/BR nodes when assigned; rendered-text
whitespace/layout semantics are not implemented.

</details>

## SVG

SVG nodes participate in the DOM and expose selected reflection and graphics
interfaces. Bounds/matrix methods return zero/identity value objects; animated
values have no animation engine.

<details>
<summary>Detailed behavior and edge cases</summary>

SVG elements share nonce, autofocus and tabIndex reflection, and expose their
nearest SVG ancestor through ownerSVGElement/viewportElement. className is a
stable baseVal/animVal facade backed by the class attribute; animVal mirrors the
base value without an animation engine. The `svg` root uses SVGSVGElement,
shape elements (circle, ellipse, rect, path, line, polyline, polygon) use
SVGGeometryElement, other listed graphics elements use SVGGraphicsElement and the
rest retain generic SVGElement wrappers. getBBox returns a zero DOMRect and
getCTM/getScreenCTM return identity DOMMatrix values, while transform,
requiredExtensions and systemLanguage retain legacy empty-string placeholders.
SVGSVGElement adds createSVGPoint/createSVGMatrix/createSVGRect and
SVGGeometryElement adds isPointInFill/isPointInStroke (false), getTotalLength (0)
and getPointAtLength (the origin). There is no SVG renderer, matrix computation,
animated transform list or full SVG interface hierarchy. DOM attributes, styles,
events and cloning continue to work.

</details>


## Verification

The [runtime tests](https://github.com/lexiforest/brimp/tree/main/tests/runtime/dom/)
record the behavior behind this reference. Safari comparisons cover the recorded
cases; they do not establish complete browser conformance. The
[field ledger](https://github.com/lexiforest/brimp/blob/main/COVERAGE.yaml) tracks
individual decisions and evidence.
