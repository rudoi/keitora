# 0082 — Loss check (light)

This compares the original grilling answers (Q1–Q23) and the first proposal (f79a295) with the current
proposal, after two refine cycles.

**Preserved:**
- own workspace (Q1/D1)
- findings-only merge (Q2/D2)
- gpui-component (Q3/D3)
- alacritty from crates.io, no GPL code (Q4/D4)
- the measurement-focused scope (Q5/D5)
- Windows only (Q6/D6)
- thresholds as guidance (Q7, Q18/D9)
- the time box (Q8/D11)
- capped builds on a quiet machine (Q9/D12)
- scratch panes only (Q10)
- the workload runner (Q12/D10)
- memory sampling points (Q13)
- the startup metric (Q14)
- rail plus switching (Q15/D7)
- hidden panes keep parsing (Q20/D8)
- switch latency (Q21)
- rail row contents (Q22)
- runner reliability rules (Q23/D10)
- friction log (Q19)

**Modified, with justification:**
- **Burst size, 5 MB → 1 MB live, plus replay for the under-load cases (D15):** long bursts on the
  shared herdr server can make the installed Keitora flag herdr as down.
- **Repeats, 5 → 3 for live bursts and memory:** bounds the load on the shared server. Typing keeps 5.
- **The pane shell is cmd, not `pwsh -NoProfile` (D13):** herdr can't pick the program. cmd also avoids
  PSReadLine prediction text and shared history.
- **Pane count fixed at 4 (D17), was 1–9:** bounds herdr memory.
- **Key encoding is new work (D14):** Keitora has no Rust encoder to reuse.
- **Typing-under-load now judges the UI only on the frame-read → painted hop:** with live load, the
  numbers mostly measured herdr contention.

**Dropped on purpose, by the user:**
- the twin Tauri reference app (Q11)
- the 2×2 grid (Q15)
- the show/hide toggle (Q16; switching covers hidden panes)

**Dropped by accident:** none found.
