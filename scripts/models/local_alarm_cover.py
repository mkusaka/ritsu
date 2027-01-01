#!/usr/bin/env python3
"""Boundary model for handing one 1 ms alarm to a private bell.

A cover is a committed alarm or request, not a worker's role bit. Service
is instantaneous when a committed deadline is reached. This checks the
required overlap of covers, not native scheduling or a proposed implementation.
"""
from collections import deque
from dataclasses import dataclass, replace

DUE, SLOW = 1_001, 10_000  # Registered 1 us into the lookout's 10 ms sleep.


@dataclass(frozen=True)
class Cover:
    event: bool = False
    bell: bool = False
    lookout: int = SLOW

    def service(self):
        return min(self.lookout, DUE if self.event or self.bell else SLOW)


def transfers(state, fault):
    if not state.event:
        yield 'event waiter commits the timer', replace(state, event=True)
    else:
        uncovered = not state.bell and state.lookout > DUE
        look = DUE if uncovered and fault != 'event leaves without a handoff' else state.lookout
        yield 'event waiter leaves', replace(state, event=False, lookout=look)
    if not state.bell:
        # A private nap need not install a duplicate timer if the event waiter covers it.
        if not state.event:
            yield 'owner commits a private deadline', replace(state, bell=True)
    else:
        uncovered = not state.event and state.lookout > DUE
        look = DUE if uncovered and fault != 'owner wakes without a handoff' else state.lookout
        yield 'unrelated wake ends the private deadline', replace(state, bell=False, lookout=look)
    if state.event or state.bell:
        yield 'lookout releases its duplicate cover', replace(state, lookout=SLOW)


def witness(initial, fault=''):
    steps = deque([(initial, ())])
    seen = {initial}
    while steps:
        state, path = steps.popleft()
        if state.service() > DUE:
            return path, state.service() - DUE
        for action, next_state in transfers(state, fault):
            if next_state not in seen:
                seen.add(next_state)
                steps.append((next_state, (*path, action)))
    return None


def main():
    # The current guarded alarm can serve at the deadline with ideal scheduling.
    start = Cover(lookout=DUE)
    assert witness(start) is None
    for fault, initial in [('wait for the registering worker to park', Cover()),
                           ('event leaves without a handoff', Cover(event=True)),
                           ('owner wakes without a handoff', Cover(bell=True))]:
        waits, late = witness(initial, fault)
        assert late == 8_999, (fault, waits, late)
        print(f'Rejected {fault}: {"; ".join(waits) or "owner can still be in its poll"}; {late} us late')
    print('Covered through every explored handoff when the next cover is committed before release.')


if __name__ == '__main__':
    main()
