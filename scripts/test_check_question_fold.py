"""Tests for check_question_fold.py (Mill Board #1712)."""
import unittest

from check_question_fold import asked, losses

OLD = """# Open questions
- [ ] Q6 (2026-11-16, n): Plain question.
- [ ] Q41 (2026-11-29, n for the fix; y before non-Linux): Conditional one.
- [ ] Q-MB1 (2026-12-07, y): Letter-coded.
- [x] Q5 → D16. (2026-11-16, n): Answered, not checked.
"""
DECISIONS = "| D | Date |\n| --- | --- |\n| D16 | 2026-11-16 |\n| D34 | 2026-11-20 |\n"
KEPT = (
    "- [ ] Q6 (2026-11-16, n): Plain question.\n"
    "- [ ] Q41 (2026-11-29, n): Blocking: n for the fix; y before non-Linux. Conditional one.\n"
    "- [ ] Q-MB1 (2026-12-07, y): Letter-coded.\n"
)


class LossesTest(unittest.TestCase):
    def test_kept_questions_pass(self) -> None:
        self.assertEqual(losses(OLD, KEPT, DECISIONS), [])

    def test_blocking_until_condition_passes(self) -> None:
        old = "- [ ] Q3 (2026-11-20, n until Phase 3): Who owns it?\n"
        self.assertEqual(losses(old, old, DECISIONS), [])

    def test_lost_blocking_until_condition_is_reported(self) -> None:
        old = "- [ ] Q3 (2026-11-20, n until Phase 3): Who owns it?\n"
        new = "- [ ] Q3 (2026-11-20, n): Who owns it?\n"
        self.assertEqual(
            losses(old, new, DECISIONS), ["Q3: blocking condition lost: 'n until Phase 3'"]
        )

    def test_condition_with_parentheses_keeps_its_suffix(self) -> None:
        old = "- [ ] Q3 (2026-11-20, n until Phase 3 (QA) and release approval): Who owns it?\n"
        self.assertEqual(losses(old, old, DECISIONS), [])
        new = "- [ ] Q3 (2026-11-20, n until Phase 3 (QA)): Who owns it?\n"
        self.assertEqual(
            losses(old, new, DECISIONS),
            ["Q3: blocking condition lost: 'n until Phase 3 (QA) and release approval'"],
        )

    def test_condition_with_an_embedded_delimiter_keeps_its_suffix(self) -> None:
        old = (
            "- [ ] Q3 (2026-11-20, n until Phase 3 (QA): sign-off and release approval): "
            "Who owns it?\n"
        )
        self.assertEqual(losses(old, old, DECISIONS), [])
        new = "- [ ] Q3 (2026-11-20, n until Phase 3 (QA)): Who owns it?\n"
        self.assertEqual(
            losses(old, new, DECISIONS),
            ["Q3: blocking condition lost: 'n until Phase 3 (QA): sign-off and release approval'"],
        )

    def test_an_unclosed_old_cell_is_reported(self) -> None:
        old = OLD + "- [ ] Q9 (2026-11-20, n until Phase 3 (QA: Who owns it?\n"
        self.assertIn("Q9: blocking cell in OLD never closes", losses(old, KEPT, DECISIONS))

    def test_condition_copied_into_the_text_does_not_hide_a_short_cell(self) -> None:
        old = (
            "- [ ] Q3 (2026-11-20, n until Phase 3 (QA): sign-off and release approval): "
            "Who owns it?\n"
        )
        new = (
            "- [ ] Q3 (2026-11-20, n until Phase 3 (QA)): Who owns it? "
            "Blocking: n until Phase 3 (QA): sign-off and release approval\n"
        )
        self.assertEqual(
            losses(old, new, DECISIONS),
            ["Q3: blocking condition lost: 'n until Phase 3 (QA): sign-off and release approval'"],
        )

    def test_dateless_cell_keeps_its_commas(self) -> None:
        old = "- [ ] Q3 (2026-11-20, n until QA, then wait until release): Who owns it?\n"
        new = "- [ ] Q3 (n until QA, then wait until release): Who owns it?\n"
        self.assertEqual(losses(old, new, DECISIONS), [])

    def test_missing_question_is_reported(self) -> None:
        new = KEPT.replace("- [ ] Q6 (2026-11-16, n): Plain question.\n", "")
        self.assertEqual(losses(OLD, new, DECISIONS), ["Q6: missing"])

    def test_lost_condition_is_reported(self) -> None:
        new = KEPT.replace("Blocking: n for the fix; y before non-Linux. ", "")
        self.assertEqual(
            losses(OLD, new, DECISIONS),
            ["Q41: blocking condition lost: 'n for the fix; y before non-Linux'"],
        )

    def test_flipped_bare_flag_is_reported(self) -> None:
        new = KEPT.replace("Q-MB1 (2026-12-07, y)", "Q-MB1 (2026-12-07, n)")
        self.assertEqual(losses(OLD, new, DECISIONS), ["Q-MB1: blocking flag y became n"])

    def test_flipped_conditional_flag_is_reported(self) -> None:
        new = KEPT.replace("Q41 (2026-11-29, n)", "Q41 (2026-11-29, y)")
        self.assertEqual(losses(OLD, new, DECISIONS), ["Q41: blocking flag n became y"])

    def test_close_by_known_decision_is_still_reported(self) -> None:
        new = KEPT.replace("- [ ] Q6 (2026-11-16, n): Plain question.", "- [x] Q6 → D34")
        self.assertEqual(
            losses(OLD, new, DECISIONS),
            ["Q6: closed in the export (→ D34); confirm the decision answers it, then pass --allow-closed"],
        )

    def test_confirmed_close_by_known_decision_passes(self) -> None:
        new = KEPT.replace("- [ ] Q6 (2026-11-16, n): Plain question.", "- [x] Q6 → D34")
        self.assertEqual(losses(OLD, new, DECISIONS, frozenset({"Q6"})), [])

    def test_confirmed_close_by_unknown_decision_is_reported(self) -> None:
        new = KEPT.replace("- [ ] Q6 (2026-11-16, n): Plain question.", "- [x] Q6 → D99")
        self.assertEqual(
            losses(OLD, new, DECISIONS, frozenset({"Q6"})),
            ["Q6: closed without a known decision: D99"],
        )

    def test_confirmed_abandoned_is_reported(self) -> None:
        new = KEPT.replace("- [ ] Q6 (2026-11-16, n): Plain question.", "- [x] Q6 → abandoned")
        self.assertEqual(
            losses(OLD, new, DECISIONS, frozenset({"Q6"})),
            ["Q6: closed without a known decision: abandoned"],
        )

    def test_closing_a_gated_question_is_reported(self) -> None:
        new = KEPT.replace(
            "- [ ] Q41 (2026-11-29, n): Blocking: n for the fix; y before non-Linux. Conditional one.",
            "- [x] Q41 → D16",
        )
        self.assertEqual(
            losses(OLD, new, DECISIONS),
            ["Q41: closed in the export (→ D16); confirm the decision answers it, then pass --allow-closed"],
        )

    def test_answered_old_questions_are_not_required(self) -> None:
        old = "- [x] Q5 → D16. (2026-11-16, n): a\n- [ ] Q6 (2026-11-16, n): b\n"
        self.assertEqual(losses(old, "- [ ] Q6 (2026-11-16, n): b\n", DECISIONS), [])

    def test_a_repeated_old_ref_is_reported(self) -> None:
        old = "- [ ] PT5 (2026-12-01, y): First gate.\n- [ ] PT5 (2026-12-02, n): Second question.\n"
        new = "- [ ] PT5 (2026-12-02, n): Second question.\n"
        self.assertEqual(losses(old, new, DECISIONS), ["PT5: listed more than once in OLD"])

    def test_a_repeated_new_ref_is_reported(self) -> None:
        new = KEPT + "- [x] Q6 → D34\n"
        self.assertIn("Q6: listed more than once in NEW", losses(OLD, new, DECISIONS))

    def test_an_old_with_no_questions_is_reported(self) -> None:
        self.assertEqual(
            losses("# Nothing here\n", KEPT, DECISIONS),
            ["OLD: no open question found; check its format"],
        )

    def test_table_questions_are_checked(self) -> None:
        old = (
            "| Q | Question | Recommended default |\n"
            "| --- | --- | --- |\n"
            "| Q-MB1 | How fresh? | Poll. |\n"
            "| PT5 | Hide or flag? | Hide. |\n"
        )
        kept = "- [ ] Q-MB1 (2026-12-07, n): How fresh?\n- [x] PT5 → D1060\n"
        decisions = "| D | Date |\n| --- | --- |\n| D1060 | 2026-12-09 |\n"
        self.assertEqual(asked(old).keys(), {"Q-MB1", "PT5"})
        self.assertEqual(
            losses(old, kept, decisions),
            ["PT5: closed in the export (→ D1060); confirm the decision answers it, then pass --allow-closed"],
        )
        self.assertEqual(losses(old, kept, decisions, frozenset({"PT5"})), [])
        self.assertEqual(losses(old, "- [ ] Q-MB1 (2026-12-07, n): How fresh?\n", decisions), ["PT5: missing"])

    def test_a_repeated_table_ref_is_reported(self) -> None:
        old = "| PT5 | First |\n| PT5 | Second |\n"
        self.assertIn(
            "PT5: listed more than once in OLD",
            losses(old, "- [ ] PT5 (2026-12-07, n): Second\n", DECISIONS),
        )


if __name__ == "__main__":
    unittest.main()
