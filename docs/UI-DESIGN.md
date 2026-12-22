# Designing UI and UX in Rust

The method this app is built to. Every rule carries the authority behind it and, where it can be
measured, the measurement. Written 2026-12-01 for `eframe`/`egui` on Windows.

Why it exists: the first cookie panel was designed on instinct, and instinct shipped a paste area
with no text field, a border at 1.19:1 contrast and a primary action that rendered as dark text
on a dark background. A framework would have caught all three before a user saw them.

## 1. Which authority answers which question

| Question | Authority |
| --- | --- |
| Is this readable, reachable, perceivable? | WCAG 2.2: 1.4.3 contrast, 1.4.11 non-text, 2.4.13 focus appearance, 2.5.8 target size |
| Does the interaction hold up? | Nielsen's ten heuristics (1994, reviewed 2024) |
| How much effort does this cost the user? | Laws of UX: Doherty threshold, Fitts, Hick, Miller |
| Does it look like it belongs on Windows? | Fluent / WinUI 3 spacing and the Segoe UI Variable type ramp |
| Is the hierarchy legible? | Refactoring UI: weight, colour and space before borders and boxes |
| Which pattern fits this job? | Tidwell, `Designing Interfaces` (patterns catalogue) |
| What will the toolkit actually do? | The egui and eframe crate source, and the AccessKit docs |

No single one of these is enough. WCAG does not know what a playlist is, WinUI does not know
about clipboard confidence, and the heuristics do not give numbers. Use each for its own question.

## 2. Design system

### Type

| Role | Size | Why |
| --- | --- | --- |
| Heading | 19.0 | section titles; one per surface |
| Body | 13.5 | default; close to the Windows 14 epx body |
| Small | 11.0 → raise to 12.0 | 11 is below the Windows Caption ramp; do not go lower for anything read |
| Monospace | 12.0 | counts, ids, timings |

Windows' own ramp for reference: Caption 12, Body 14, Subtitle 20, Title 28, Display 68, in
Segoe UI Variable.

### Space

A 4/8 grid. WinUI's gutters are the anchor: 8 epx between related controls, 12 between a label
and its control, 16 between a surface and its edge, 24 between sections. Two values that are not
on the grid are a smell.

### Targets

| Class | Minimum | Why |
| --- | --- | --- |
| Any pointer target | 24x24 | WCAG 2.5.8 AA floor |
| Desktop control height | 32 | Fitts: acquisition cost falls with size, and Windows controls sit here |
| Primary action | 40 | one per surface, 40 tall, filled |

### Colour, measured

Contrast computed with the WCAG relative-luminance formula against the token each is drawn on.

| Token | On `SURFACE` | On `CANVAS` | Verdict |
| --- | ---: | ---: | --- |
| `INK` | 14.76 | 15.68 | body text |
| `MUTED` | 6.74 | 7.16 | secondary text |
| `FAINT` | 3.67 | 3.89 | **not body text**; 1.4.3 fails below 4.5 |
| `LINE` | 3.12 | 3.32 | border token (raised 2026-12-22 from #24272D so the unselected queue-card ring meets 1.4.11 3:1) |
| accent | 8.88 | 9.44 | primary and focus |
| `INK` **on accent** | 1.66 | — | **never text on the accent fill** |
| `CANVAS` **on accent** | 8.88 | 9.44 | the only readable text colour on a primary button |
| `FAILED` | 5.53 | 5.87 | errors |
| `DONE` | 8.25 | 8.77 | success |

Consequence: `LINE` was raised to 3.12:1 so it can act as a border (2026-12-22). Every input still
pairs a filled surface with a border that turns accent on focus. Buttons are keyboard-focusable and
draw a 2px focus ring in the fallback accent token, set once for the whole view (2026-12-22). A primary action pairs the accent fill with **canvas-dark**
text, never ink: light text on the gold accent measures 1.66:1 and fails every threshold, while
canvas text on the same fill measures 8.88:1. This was shipped in the first version of this
document as "accent fill with ink text" and caught by a visual audit, which is the argument for
measuring rather than trusting a rule of taste.

## 3. Interaction rules

1. **400 ms** is the feedback budget (Doherty threshold). Cross it and the surface owes a
   progress state, not a spinner alone.
2. **Every action changes a pixel.** A control that produces no visible delta is a defect.
3. **One primary per state.** Secondary actions get a filled but neutral treatment; destructive
   gets the failure colour and never sits beside the primary.
4. **Chunk to seven.** Group related settings into at most three sections; a sheet with a dozen
   peers in one column is a Miller's-law problem, not a space problem.
5. **Errors are local**: cause and next action at the point of failure, in the failure colour.
6. **Empty states are states**: name what is missing and offer exactly one action.
7. **Never render a secret.** Show a masked tail and a count.

## 4. What the audit found

Measured on the shipped UI, before the paste fix.

| Finding | Measurement | Authority | Fix |
| --- | --- | --- | --- |
| Paste area accepted no input | no model field written by typing; `Event::Paste` consumed nowhere | heuristics 1 and 9, egui mechanics | real `TextEdit`, explicit focus, event handling |
| Five controls were `frame(false)` | 5 occurrences | heuristic 1 | filled 40-tall buttons |
| Secondary text on `FAINT` | 12 occurrences at 3.67:1 | WCAG 1.4.3 | raise to `MUTED` (6.74) |
| Borders drawn in `LINE` | 1.19:1 | WCAG 1.4.11 | filled surface plus accent focus border |
| Control heights of 30 and 32 | 4 at 30, 4 at 32 | Fitts, WinUI | 32 minimum, 40 primary |
| Small text at 11 | 1 style role | Windows Caption 12 | raise to 12 |
| Settings sheet presented about a dozen controls at once | one column, no grouping | Miller, Hick | three sections, advanced folded |

## 5. Mechanics that bite in egui

- **Paste is not global.** `egui-winit` emits `Event::Paste` for Ctrl+V and Shift+Insert, and
  `TextEdit` is the only widget that consumes it. A custom paste surface must read the event
  itself. No `TextEdit`, no Ctrl+V.
- **Focus is explicit.** Request it with `memory.request_focus(id)`; a widget proves it with
  `response.has_focus()`.
- **`add_sized` centres by construction.** It lays out with `centered_and_justified`, which is
  why table cells and single-line fields drifted to the middle. Use `allocate_ui_with_layout`
  for left-aligned content.
- **Accessibility is a feature flag.** eframe enables AccessKit by default; this crate builds
  with `default-features = false` and therefore exposes nothing to a screen reader until the
  feature is put back.
- **Long lists need `ScrollArea::show_rows`**, which draws only the visible range; five thousand
  tracks cannot be laid out per frame.
- **Repaint on demand**: `request_repaint_after` beats polling every frame.

## 6. Process

1. Name the model field behind every control; no field, no control.
2. Write the states before the pixels: empty, loading, ready, error, and what each one shows.
3. Pick the authority for the question being decided, and say which one.
4. Measure: contrast ratios, target sizes, spacing against the grid.
5. Drive it headless with `egui_kittest` (roles, labels, clicks), then capture it with a real
   screenshot before claiming it looks right.
6. Review against the checklist below, not against taste.

## 7. Review checklist

1. Every control has a named model field.
2. Every text and border colour has a computed ratio against its real background.
3. Every target meets 24x24, 32 tall for desktop controls, 40 for the primary.
4. Every input shows focus.
5. Ctrl+V works where a user would try it, and a button exists that cannot fail silently.
6. Every failure names a cause and a next action.
7. Every empty state names the gap and one action.
8. Nothing secret is rendered.
9. Long lists are virtualised, and no surface polls per frame.
10. A real capture backs the claim.

## References

- WCAG 2.2 Understanding documents: Contrast (Minimum) 1.4.3, Non-text Contrast 1.4.11,
  Focus Appearance 2.4.13, Target Size (Minimum) 2.5.8.
- Nielsen, `10 Usability Heuristics for User Interface Design`, NN/g.
- Yablonski, `Laws of UX`: Doherty Threshold, Fitts's Law, Hick's Law, Miller's Law.
- Microsoft, `Content layout and spacing` and `Typography in Windows` (Fluent, WinUI 3).
- Wathan and Schoger, `Refactoring UI`.
- Tidwell, `Designing Interfaces`.
- egui and eframe crate sources for the pin in use; `docs/accessibility.md` in the egui repository.
