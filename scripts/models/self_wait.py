"""Self wake, transfer and publication cuts. Times in us; no kernel or lock delay."""
from dataclasses import dataclass, replace
from itertools import product


@dataclass(frozen=True)
class State:
    running: bool = True
    private: bool = False
    event: bool = False
    lookout: int = 10000
    first: int = 1000
    foreign: int = 0

    def cover(self):
        return self if self.event else replace(self, lookout=min(self.lookout, self.first))

    def deadline(self):
        # Before Pending the same task cannot be polled, but a different observer can run.
        return self.foreign if self.running else self.first


def steps(s, cut):
    if s.running:
        if not s.foreign:
            for name, due in [('earlier', 900), ('replacement', 1000), ('later', 1100)]:
                t = replace(s, first=min(s.first, due), foreign=due)
                yield name, t if cut == name else t.cover()
        # Intermediate runtime-only steps do not block and run no callbacks.
        t = replace(s, running=False)
        if not s.event:
            yield 'take role and commit', replace(t, event=True, lookout=10000)
        for name in ('again', 'queued', 'private'):
            t = replace(t, private=name == 'private')
            yield name, t if cut == name else t.cover()
    if s.event:
        t = replace(s, event=False)
        yield 'unrelated event', t if cut == 'exit' else t.cover()
    elif not s.private:
        # A different worker can commit, then L can discard its duplicate timeout.
        yield 'peer commits', replace(s, event=True, lookout=10000)


def alarms(cut=None):
    seen = set()
    todo = [(State(), ())]
    while todo:
        state, path = todo.pop()
        if state in seen:
            continue
        seen.add(state)
        due = state.deadline()
        if due and not state.event and state.lookout > due:
            return path, state.lookout - due
        todo.extend((next_state, (*path, action)) for action, next_state in steps(state, cut))
    print(len(seen), 'alarm states')


def help(cut=None):
    # Interleave the two ordered steps on each side of the sleeper-bit handshake.
    for kind, order in product(('spawn', 'wake'), ('PSBR', 'PBSR', 'PBRS', 'BPSR', 'BPRS', 'BRPS')):
        bit = offered = called = False
        for step in order:
            if step == 'P':
                offered = cut != kind
            elif step == 'S':
                called |= bit and offered and cut != 'signal'
            elif step == 'B':
                bit = True
            elif step == 'R':
                called |= offered and cut != 'recheck'
        if not called:
            return kind, order, 10000
    # Last publication may be arbitrarily far into the turn. A computing peer
    # may just have missed the turn; check every phase up to its next patrol.
    for phase in range(1101):
        if phase + 1100 > 3000:
            return 'busy', phase, phase + 1100
    print('12 offer orders and 1101 busy phases')


if __name__ == '__main__':
    assert alarms() is None and help() is None
    for model, cuts in [(alarms, ('earlier', 'replacement', 'later', 'again', 'queued', 'private', 'exit')),
                        (help, ('spawn', 'wake', 'signal', 'recheck'))]:
        for cut in cuts:
            witness = model(cut)
            assert witness, cut
            print('refused', cut, witness)
