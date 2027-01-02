from pathlib import Path
import runpy
import socket
import unittest

ECHO = runpy.run_path(str(Path(__file__).with_name("echo-cost.py")))


class EchoCost(unittest.TestCase):
    def test_park_requires_two_worker_waits(self):
        both_waiting = ECHO["both_waiting"]
        self.assertTrue(both_waiting(["__arm64_sys_epoll_pwait", "futex_wait_queue"]))
        self.assertTrue(both_waiting(["ep_poll", "__x64_sys_epoll_wait"]))
        self.assertFalse(both_waiting(["ep_poll"]))
        self.assertFalse(both_waiting(["ep_poll", "0"]))
        self.assertFalse(both_waiting(["ep_poll", "inet_csk_accept"]))

    def test_peer_checks_every_byte_and_detects_early_close(self):
        for sent, error in ((b"abcabc", None), (b"abcabd", ValueError), (b"abc", EOFError)):
            peer, server = socket.socketpair()
            with self.subTest(sent=sent), peer, server:
                server.sendall(sent)
                server.shutdown(socket.SHUT_WR)
                if error:
                    with self.assertRaises(error):
                        ECHO["exchange"](peer, b"?", b"abc", 2)
                else:
                    ECHO["exchange"](peer, b"?", b"abc", 2)
                self.assertEqual(server.recv(2), b"??")


if __name__ == "__main__":
    unittest.main()
