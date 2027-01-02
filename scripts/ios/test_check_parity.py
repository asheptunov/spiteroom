import copy
import unittest

import check_parity as check


class ParityChecks(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.parity = check.read_csv(check.ROOT / check.PARITY, check.PARITY_HEADER)
        cls.decisions = check.read_csv(check.ROOT / check.DECISIONS, check.DECISION_HEADER)

    def test_detects_stale_workbook(self):
        workbook = check.xlsx_rows(check.ROOT / check.WORKBOOK)
        workbook["Parity"][1][4] = "Matched"
        errors = check.workbook_matches(workbook, self.parity, self.decisions)
        self.assertEqual(errors, ["parity.xlsx: Parity row 2 differs from CSV"])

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
