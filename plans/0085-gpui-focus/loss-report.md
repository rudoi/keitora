# 0085 — Loss check (light)

The first proposal (0b79898) is compared with the revised one.

**Preserved:** F1 to F15, except as noted below.

**Modified, with justification:**
- The work is split into 0085a and 0085b, because it was too big for one run.
- The safety rules got stronger: G1 owned panes and exact argv shapes, G2 a sweep that skips live instances, G3 a serial create queue, G4 gated live runs, G5 an Opener that records by default.
- Selection, links and search now sit on top of a `RowReader` adapter instead of a 1:1 port, because the TS code reads xterm buffer APIs.
- Image paste uses GPUI native clipboard and saves in its own format.
- Themes are data selected with a flag; there is no menu.

**Dropped on purpose:**
- S1, selection following text
- the theme menu
- the scratch label, because a rename would change herdr state

**Dropped by accident:** none.
