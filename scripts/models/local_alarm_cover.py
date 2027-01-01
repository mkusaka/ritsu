#!/usr/bin/env python3
"""Boundary model for handing off one 1 ms alarm.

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
    resting: bool = False

    def service(self):
        # Even granting a 10 ms rescue to a lookout that was left resting.
        return min(SLOW if self.resting else self.lookout, DUE if self.event or self.bell else SLOW)


def transfers(state, fault):
    if not state.event:
        yield 'event waiter commits the timer', replace(state, event=True)
    else:
        uncovered = not state.bell and (state.resting or state.lookout > DUE)
        look = DUE if uncovered and fault != 'event leaves without a handoff' else state.lookout
        rest = state.resting and (not uncovered or fault == 'event leaves while lookout rests')
        yield 'event waiter leaves', replace(state, event=False, lookout=look, resting=rest)
        if not state.resting:
            yield 'lookout rests under event coverage', replace(state, lookout=SLOW, resting=True)
    if not state.bell:
        # A private nap need not install a duplicate timer if the event waiter covers it.
        if not state.event:
            yield 'owner commits a private deadline', replace(state, bell=True)
    else:
        uncovered = not state.event and (state.resting or state.lookout > DUE)
        look = DUE if uncovered and fault != 'owner wakes without a handoff' else state.lookout
        yield 'unrelated wake ends the private deadline', replace(state, bell=False, lookout=look,
                                                                 resting=state.resting and not uncovered)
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


def backstop(fault=''):
    # The first tick precedes expiry. Test both sides of the worker's wait
    # commitment, including a poll that never reaches that commitment.
    for commit in (None, 999, 1_000):
        for leave in (None, 1_000):
            tick = SLOW if fault == 'silent registration on a slow tick' else 1_000
            request = None if fault == 'forget covered registration' else DUE
            if commit is not None:
                request = None
                if leave is None:
                    continue  # The worker samples the store and waits until DUE.
                if fault != 'skip exit recheck':
                    request = DUE
            # After a tick the next regular look is too late. A retained
            # request shortens it, even when enrollment signalled nobody.
            service = tick if tick > DUE else min(tick + 1_000, request or SLOW)
            if service > DUE:
                return commit, leave, service - DUE
    return None


def main():
    assert backstop() is None
    for fault, expected in [('silent registration on a slow tick', 8_999), ('forget covered registration', 999),
                            ('skip exit recheck', 999)]:
        commit, leave, late = backstop(fault)
        assert late == expected
        print(f'Rejected {fault}: commit={commit}, leave={leave}; {late} us late')
    # The current guarded alarm can serve at the deadline with ideal scheduling.
    start = Cover(lookout=DUE)
    assert witness(start) is None
    for fault, initial in [('wait for the registering worker to park', Cover()),
                           ('event leaves without a handoff', Cover(event=True)),
                           ('owner wakes without a handoff', Cover(bell=True)),
                           ('event leaves while lookout rests', Cover(event=True, resting=True))]:
        waits, late = witness(initial, fault)
        assert late == 8_999, (fault, waits, late)
        print(f'Rejected {fault}: {"; ".join(waits) or "owner can still be in its poll"}; {late} us late')
    print('Covered through every explored handoff when the next cover is committed before release.')


if __name__ == '__main__':
    main()
