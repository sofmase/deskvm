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

    def test_snapshot(self):
        html = board.render(board.parse(self.item), "Version <1>")
        self.assertIn("&lt;New&gt;", html)
        self.assertIn("Version &lt;1&gt;", html)
        self.assertIn('id="PM-01"', html)
        self.assertNotIn("<script src", html)


if __name__ == "__main__":
    unittest.main()
