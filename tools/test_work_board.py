"""Keep delivery IDs, acceptance evidence and offline rendering reliable."""
import unittest
import work_board as board


class WorkBoard(unittest.TestCase):
    def setUp(self):
        self.item = "| PM-01 | Active | Mac | <New> | Review the screen | Run the test |"

    def test_bad_state_missing_fields_duplicate(self):
        for text in ("", self.item + "\n" + self.item, self.item.replace("Active", "Finished"),
                     self.item.replace("Review the screen", ""), self.item[1:],
                     self.item.replace("Active", "Checked"), self.item.replace("Active", "Released")):
            with self.assertRaises(ValueError):
                board.parse(text)

    def test_removed_item(self):
        before = board.parse(self.item)
        after = board.parse(self.item.replace("PM-01", "PM-02"))
        with self.assertRaisesRegex(ValueError, "PM-01"):
            board.keep_ids(before, after)

    def test_receipt(self):
        tag, commit = "v0.1.1-dev.37", "a" * 40
        rows = board.parse("\n".join((
            "| REL-02 | Active | Release | Publish dev.37 | Check downloads | Pending |",
            "| UX-05 | Checked | Mac | Home | Check | tools/test_library_navigation.py |",
            "| UX-06 | Checked | QA | Layout | Check | tools/test_agent_library.py |",
            self.item.replace("Active", "Review"),
        )))
        receipt = f"DeskVM verified {commit} REL-02 UX-05"
        release = dict(tagName=tag, isDraft=False, body="Notes\r\n" + receipt + "\r\n",
                       assets=[dict(name=n, state="uploaded", size=1) for n in board.release_files(tag)])
        result = board.apply_receipt(rows, tag, commit, release)
        self.assertEqual([r[1] for r in result.values()], ["Released", "Released", "Checked", "Review"])
        self.assertEqual(rows["REL-02"][1], "Active")
        self.assertIn("dev.37", result["UX-05"][-1])
        self.assertIn('data-state="Open">Open · 1', board.render(result, "tag"))
        for change in (dict(tagName=tag+"0"), dict(isDraft=True), dict(assets=release["assets"][1:]),
                       dict(body=""), dict(body=receipt.replace(commit, "b"*40)),
                       dict(body=receipt+"\n"+receipt), dict(body=receipt+" PM-01"),
                       dict(body=receipt+" UX-05"), dict(body=receipt+" UX-99"),
                       dict(body=receipt.replace("REL-02 ", ""))):
            with self.subTest(change=change), self.assertRaises(ValueError):
                board.apply_receipt(rows, tag, commit, {**release, **change})
        self.assertEqual(rows["PM-01"][1], "Review")

    def test_snapshot(self):
        html = board.render(board.parse(self.item), "Version <1>")
        self.assertIn("&lt;New&gt;", html)
        self.assertIn("Version &lt;1&gt;", html)
        self.assertIn('id="PM-01"', html)
        self.assertNotIn("<script src", html)


if __name__ == "__main__":
    unittest.main()
