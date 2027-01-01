# Design

Direction: calm, with the answer at the center. Tokens live in `src/look.rs`.

- **Color:** the dark theme is warm, charcoal brown (`#1D1916`) with cream text and a honey accent (`#E0A766`). The light theme is neutral with a faint green tint and a pine green accent (`#1D6B57`). The accent is only for send, links, the cursor and running status. The theme follows Windows; `NANOBOT_GUI_THEME=light|dark` overrides it.
- **Type:** Segoe UI Variable, falling back to Segoe UI. Answers 15px at 1.65 line height; interface 14px; captions 12px. Code in Cascadia Code or Consolas.
- **Sizes:** sidebar 256px, reading column up to 744px, list rows 34px, radii 7px and 12px.
- **Tool activity:** one line per turn ("8 steps · 23 s"), opened when needed. Narration in between is folded too (`src/transcript.rs`).
- **User messages:** bubble on the right. Answers have no bubble.
- **Motion:** only the spinner and the text fade while streaming.
