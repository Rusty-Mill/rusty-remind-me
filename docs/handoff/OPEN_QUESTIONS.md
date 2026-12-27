# Open questions: rusty-remind-me

Generated from remind-me on 2026-12-27 by `rusty-remind-me export --template questions --project rusty-remind-me`; do not hand-edit.
Q1001 and up are global; lower numbers are this project's legacy numbers.

- [ ] Q1005 (2026-12-09, n): R4 hive switch (cutover plan Q9 follow-up to Q1004, D1072): which tunnel hostname and ingress rule does memory.baileyfam.us point to at the switch, and where does the claude.ai connector (remote MCP) container run on hive? The hive pod shows no connector container, and the current remindme host runs one. Needed: (1) the Cloudflare Tunnel public hostname entry and its service target for memory.baileyfam.us after the repoint (hive's Traefik route to port 5199, as memory-hive.baileyfam.us does today, or the tunnel straight to the pod); (2) whether the connector runs as a fourth container in the pod, as its own rootless container, or stays on the remindme host until retired. Recommend: repoint the existing tunnel hostname to hive's Traefik route (same as memory-hive), connector as a fourth container in the pod, decided when the Quadlets are written (phase C), checked on the dry copy before gate F. Owner of the answer is Nano or whoever holds the tunnel and Traefik config; the caller can read the remindme host's tunnel config and the homelab-images Traefik file to propose exact values. — interim: Build steps do not depend on it; resolve before the Quadlets are written (phase C) and before gate F (the switch). Do not repoint memory.baileyfam.us until answered. recommend: Repoint the tunnel hostname to hive's Traefik route; connector as a fourth container in the pod
- [ ] Q1064 (2026-12-27, n): scripts/check_question_fold.py (at 27e89e1): when the hand-written OLD row has an empty blocking-flag value, `Asked.flag` is "" and the flag comparison (`if question.flag and entry.flag != question.flag`) is skipped silently, so a lost or changed flag passes. Should an empty or missing flag in OLD be reported as a problem (or require an explicit allow) instead of skipping the check? — recommend: Report an OLD row with no y/n flag as a problem; keep a per-ref allow flag for a known flagless row.
- [ ] Q1065 (2026-12-27, n): scripts/check_question_fold.py (at 27e89e1): the condition cell is taken whole as the blocking condition unless it is exactly "y" or "n" (line 112), so a card reference or other note in that cell (for example "n, card #1717") is misread as a conditional blocking note and must then appear word for word in the export. Should the parser recognise a plain card or decision reference after the flag and not treat it as a condition? — recommend: Treat a cell that is only a flag plus card/decision references as unconditional; keep word-for-word matching for real 'n for X; y before Y' notes.
- [ ] Q1066 (2026-12-27, n): `decisions normalize` still proposes retyping a fact whose content opens with "<project> D<n>" (D32's "opens by defining a decision ref" rule, applied by D83's retype bucket), including facts deliberately retyped from decision to fact during the #1712 folds (twins and history notes such as the three Let Em Loose retypes of 2026-12-26 and rusty_term's 62 retypes, D1250). Should normalize skip such facts, e.g. ones marked duplicate_of or retyped by a fold, so a rerun does not undo the fold? — recommend: Exclude facts carrying metadata.duplicate_of (or a fold retype marker) from the retype bucket; list them as 'mentions' instead.
- [ ] Q1067 (2026-12-27, n): remind_me_update runs the decision contradiction check and writes metadata.contested_with (D1032) on both memories of a flagged pair. A scripted fold that writes with if_version or compares exact metadata then sees drift on the partner row it never touched (Let Em Loose fold, 2026-12-26: stopped at D376 after D374 was updated; the resume script had to tolerate it). Should update skip the contradiction write, or should it at least not change the partner's version or metadata as part of an unrelated update? — interim: Fold and import scripts ignore metadata.contested_with when comparing a row with its plan. recommend: Keep flagging on add only, or have update report candidates without writing contested_with on the partner.
- [ ] Q1068 (2026-12-27, n): docs/design/pack-switch-plan.md is stale now that card #1712 is done (last switch rusty_mill #2679, merged 2026-12-27): its Status line still says "approved", and §4.4 (rusty_term's two logs) still recommends option (a), one file with gui-design's as a pointer, which D1154 rejected; the split was built as `--only/--except ref:gui-design` filters (D1155, D1256). The plan should be updated by a docs PR: status complete with the date and last PR, §4.4 pointing at D1154/D1256. — recommend: Docs-only PR: Status 'complete 2026-12-27 (rusty_mill #2679)'; §4.4 replaced by a pointer to D1154, D1155, D1256; no other text changed.
- [ ] Q1069 (2026-12-27, n): rusty-remind-me's docs/handoff/packs.tsv still lists two rusty_mill rows (Wheelhouse DECISIONS.md and QUESTIONS.md) and none of rusty_mill's other 13. Neither consumer reads them: scripts/check_export_drift.sh reads each repo's own map (rusty_mill's is docs/projects/packs.tsv, which has all 15 rows) and skips rows for other repos, and scripts/check_export_seals.sh is run with REPO rusty-remind-me and skips other repos' rows too. So drift checking is unaffected; the two rows are dead and suggest the map is the cross-repo list. Remove them (or add a header note that each repo keeps its own rows)? — recommend: Remove the two rusty_mill rows in the next rusty-remind-me docs PR; no script change needed.
- [x] Q6 → D1050
- [x] Q7 → D1024
- [x] Q8 → D1025
- [x] Q15 → D1049
- [x] Q16 → D1051
- [x] Q20 → D1065
- [x] Q24 → D1052
- [x] Q29 → D1028
- [x] Q30 → D1029
- [x] Q31 → D1030
- [x] Q32 → D1031
- [x] Q35 → D1034
- [x] Q36 → D1035
- [x] Q39 → D1036
- [x] Q41 → D1012
- [x] Q44 → D1037
- [x] Q45 → D1038
- [x] Q46 → D1013
- [x] Q47 → D1039
- [x] Q48 → D1040
- [x] Q49 → D1041
- [x] Q52 → D1014
- [x] Q53 → D1042
- [x] Q54 → D1043
- [x] Q55 → D1044
- [x] Q56 → D1045
- [x] Q60 → D1047
- [x] Q62 → D1048
- [x] Q63 → D1022
- [x] Q64 → D1046
- [x] Q68 → D1053
- [x] Q71 → D1016
- [x] Q72 → D1017
- [x] Q1001 → D1002
- [x] Q1002 → D1003
- [x] Q1003 → D1004
- [x] Q1004 → D1072
- [x] Q1027 → D1234, D1256
- [x] Q1037 → D1175, D1178
- [x] Q1038 → D1178
- [x] Q1041 → D1193
- [x] Q1043 → D1203
- [x] Q1048 → D1227
- [x] Q1063 → D1282
<!-- remind-me sha256:e8c3eeecceba213e7badf68b43babd504de3946056baecbd7ea679b69d3f34ee; verify: sed '$d' FILE | sha256sum -->
