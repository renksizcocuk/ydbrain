---
name: done-checklist
description: Use at the moment you are about to say a task is done, commit, or hand over — run the DO-CONFIRM checklist; and when writing any procedure that must not skip steps (release, migration, deploy) — write it as a short READ-DO checklist (Atul Gawande, The Checklist Manifesto).
---

# Done means checked, not felt

Source: Atul Gawande, *The Checklist Manifesto* (2009). Two kinds of checklist:
- **DO-CONFIRM:** do the work from memory, then stop at a fixed pause point and confirm every item.
- **READ-DO:** for a fixed procedure, read each item and do it, like a recipe.

## The pause point
Run the DO-CONFIRM list exactly here: before reporting done, before every commit, before a handover. Never "when it seems right".

## DO-CONFIRM: before saying "done" (killer items marked !)
1. ! The acceptance gate ran after the LAST change, and its output is shown (rc, test count, screenshot).
2. ! Tests, build and the check in the running app are fresh, not from an earlier run.
3. The diff was re-read; nothing outside the task changed; no debug leftovers.
4. ! Rejected approaches (decisions, do-not-redo list) were checked; the work does not redo them.
5. Notes relied on were checked against the code before being trusted; stale notes were corrected.
6. ! Anything not verified is labelled "not verified", never "done".
7. A plain summary exists: what changed, why, the evidence, what is still open; the vault note is written.

A missed killer item means the task is not done. Fix it, then run the list again.

## Writing a READ-DO checklist
- 5 to 9 items, readable in about 90 seconds; split longer lists by phase.
- Plain words in the field's own terms; only the steps that are dangerous to skip and easy to miss.
- Try it on one real task, note every item that failed or confused, rewrite, try again.

## Sessions as a communication checklist (sign-in, time-out, sign-out)
- **Sign-in (start):** goal, current state, the rules and decisions that apply (read the status first).
- **Time-out (before a risky step):** what is about to happen, what could go wrong, how to roll back.
- **Sign-out (end):** what is verified, what is open, the next step; written as the handover.
