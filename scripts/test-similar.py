"""Check how similar.py finds functions, picks pairs and reads the accepted ones."""
from pathlib import Path
import runpy
import unittest

script = runpy.run_path(str(Path(__file__).with_name("similar.py")))
functions, candidates, accepted = (script[k] for k in ("functions", "candidates", "accepted"))


def function(name, word="call", before=""):
    body = "".join(f"    {word}_{n}(value);\n" for n in range(10))
    return f"{before}pub(crate) async fn {name}(value: [u8; 4]) {{\n{body}}}\n"


class Similar(unittest.TestCase):
    def names(self, text):
        return [name for name, _, _ in functions(text)]

    def test_functions(self):
        text = function("a") + "fn short() {}\nfn declared(x: u8);\n" + function("b")
        self.assertEqual(self.names(text), ["a", "b"])
        self.assertEqual("".join(source for _, source, _ in functions(function("a"))) + "\n",
                         function("a"))

    def test_braces_in_text(self):
        text = function("a").replace("call_3(value);", "call('{', \"}} \\\" {\"); // }")
        self.assertEqual([source + "\n" for _, source, _ in functions(text)], [text])

    def test_production_after_tests_and_block_comments(self):
        tests = '#[cfg(test)]\nmod tests {\n' + function('fixture') + '}\n'
        live = function('live').replace('call_0', '/* } */ call_0')
        self.assertEqual(self.names(tests + live), ['live'])

    def test_left_out(self):
        self.assertEqual(self.names(function("fmt") + function("drop")), [])
        for mark in ("#[test]\n", "#[ritsu::test(timeout_ms = 5)]\n#[ignore]\n"):
            self.assertEqual(self.names(function("a", before=mark)), [])
        self.assertEqual(self.names(function("a", before="#[inline]\n")), ["a"])
        self.assertEqual(self.names("#[cfg(test)]\nmod tests {\n" + function("a") + "}\n"), [])

    def test_candidates(self):
        found = list(functions(function("a") + function("b") + function("c", "other")))
        self.assertEqual([(x[0], y[0]) for x, y in candidates(found[:2])], [("a", "b")])

    def test_accepted(self):
        text = "# One reason\n# in two lines\na:f ~ b:g\na:f ~ b:g\n\n# Another\na:h ~ c:h\n"
        self.assertEqual(accepted(text), {"a:f ~ b:g": 2, "a:h ~ c:h": 1})
        for text in ["a:f ~ b:g\n", "# Reason\n\na:f ~ b:g\n", "# Reason\nb:g ~ a:f\n",
                     "# Reason\na:f\n", "# Reason\na:f ~ b:g ~ c:h\n"]:
            with self.assertRaises(ValueError):
                accepted(text)


if __name__ == "__main__":
    unittest.main()
