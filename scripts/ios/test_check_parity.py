import copy
import unittest

import check_parity as check


class ParityChecks(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.parity = check.read_csv(check.ROOT / check.PARITY, check.PARITY_HEADER)
        cls.actions = check.read_csv(check.ROOT / check.ACTIONS, check.ACTION_HEADER)
        cls.decisions = check.read_csv(check.ROOT / check.DECISIONS, check.DECISION_HEADER)

    def test_detects_stale_workbook(self):
        workbook = check.xlsx_rows(check.ROOT / check.WORKBOOK)
        workbook["Parity"][1][4] = "Matched"
        errors = check.workbook_matches(workbook, self.parity, self.actions, self.decisions)
        self.assertEqual(errors, ["parity.xlsx: Parity row 2 differs from CSV"])

    def test_detects_stale_actions_in_workbook(self):
        workbook = check.xlsx_rows(check.ROOT / check.WORKBOOK)
        actions = copy.deepcopy(self.actions)
        actions[0]["Verification still needed"] = "New device acceptance case"
        errors = check.workbook_matches(workbook, self.parity, actions, self.decisions)
        self.assertEqual(errors, ["parity.xlsx: Parity row 2 differs from CSV"])

    def test_actions_join_by_id_independent_of_csv_order(self):
        workbook = check.xlsx_rows(check.ROOT / check.WORKBOOK)
        self.assertEqual(check.workbook_matches(
            workbook, self.parity, list(reversed(self.actions)), self.decisions,
        ), [])

    def test_detects_missing_duplicate_or_removed_action_record(self):
        actions = copy.deepcopy(self.actions)
        removed = actions.pop(0)["ID"]
        duplicate = actions[0]["ID"]
        actions.append(copy.deepcopy(actions[0]))
        actions.append({**actions[0], "ID": "STALE-01"})
        errors = check.validate_actions(self.parity, actions)
        self.assertIn(f"Action records: missing {removed}", errors)
        self.assertIn(f"Action records: {duplicate} is assigned to 2 capabilities", errors)
        self.assertIn("Action records: unknown STALE-01", errors)

    def test_partial_requires_supported_and_outstanding_action(self):
        actions = copy.deepcopy(self.actions)
        partial_id = next(row["ID"] for row in self.parity if row["iPad status"] == "Partial")
        action = next(row for row in actions if row["ID"] == partial_id)
        for column in check.ACTION_HEADER[1:]:
            action[column] = ""
        errors = check.validate_actions(self.parity, actions)
        self.assertIn(f"{partial_id}: Partial needs supported actions or qualified engine evidence", errors)
        self.assertIn(f"{partial_id}: Partial needs missing actions or verification still needed", errors)

    def test_matched_requires_no_outstanding_action(self):
        actions = copy.deepcopy(self.actions)
        matched_id = next(row["ID"] for row in self.parity if row["iPad status"] == "Matched")
        action = next(row for row in actions if row["ID"] == matched_id)
        action["Missing actions"] = "Implement missing action"
        action["Verification still needed"] = "Exercise implemented action"
        errors = check.validate_actions(self.parity, actions)
        self.assertIn(f"{matched_id}: Matched conflicts with recorded missing actions", errors)
        self.assertIn(f"{matched_id}: Matched conflicts with outstanding verification", errors)

    def test_saved_workbook_layout(self):
        self.assertEqual(check.workbook_layout(check.ROOT / check.WORKBOOK, len(self.parity)), [])

    def test_detects_unrecorded_exclusion(self):
        parity = copy.deepcopy(self.parity)
        parity[0]["Scope"] = "Excluded"
        parity[0]["iPad status"] = "Excluded"
        errors = check.validate_registry(check.ROOT, parity, self.decisions)
        self.assertIn("PLAT-01: exclusion or deferral needs a recorded scope decision", errors)

    def test_detects_missing_action(self):
        parity = copy.deepcopy(self.parity)
        row = next(row for row in parity if "Undo" in check.items(row["Semantic actions"]))
        row["Semantic actions"] = ";".join(
            action for action in check.items(row["Semantic actions"]) if action != "Undo"
        )
        errors = check.validate_registry(check.ROOT, parity, self.decisions)
        self.assertIn("Semantic actions: missing Undo", errors)

    def test_detects_missing_desktop_carryover(self):
        parity = copy.deepcopy(self.parity)
        row = next(row for row in parity if "V1-001" in check.items(row["V1 carryover"]))
        row["V1 carryover"] = ";".join(
            item for item in check.items(row["V1 carryover"]) if item != "V1-001"
        )
        errors = check.validate_registry(check.ROOT, parity, self.decisions)
        self.assertIn("V1 carryover: missing V1-001", errors)

    def test_detects_parity_without_ipad_evidence(self):
        parity = copy.deepcopy(self.parity)
        row = next(row for row in parity if row["iPad evidence"] == "—")
        row["iPad status"] = "Matched"
        errors = check.validate_registry(check.ROOT, parity, self.decisions)
        self.assertIn(f"{row['ID']}: Matched needs iPad evidence", errors)


if __name__ == "__main__":
    unittest.main()
