"""Check narrow async correctness conventions in Rust source."""
import argparse
from pathlib import Path
import re

from tree_sitter import Language, Parser
import tree_sitter_rust

PARSER = Parser(Language(tree_sitter_rust.language()))


def fields(node, *names):
    return tuple(node.child_by_field_name(name) if node is not None else None for name in names)


def children(node):
    return [child for child in node.named_children if not child.is_extra] if node is not None else []


def leaf(node):
    """The last component of a path, or the node itself when unqualified."""
    return (fields(node, 'name')[0] or node).text if node is not None else b''


def method(node):
    function, args = fields(node, 'function', 'arguments')
    receiver, name = fields(function, 'value', 'field')
    return receiver, leaf(name), children(args)


def acquisition(node):
    receiver, name, _ = method(node)
    _, inner, args = method(receiver)
    return name in (b'unwrap', b'expect') and inner == b'lock' and not args


def release(node):
    if node.type != 'expression_statement':
        return None
    function, args = fields(next(iter(children(node)), None), 'function', 'arguments')
    if function is not None and function.text in (b'drop', b'std::mem::drop', b'core::mem::drop'):
        args = children(args)
        if len(args) == 1 and args[0].type == 'identifier':
            return args[0].text
    return None


def callbacks(node, guards, wakers, visible):
    if node.type in ('function_item', 'mod_item', 'macro_definition', 'macro_invocation'):
        return
    if node.type == 'block':
        guards, wakers = guards.copy(), wakers.copy()
        for item in children(node):
            yield from callbacks(item, guards, wakers, visible)
            if item.type == 'let_declaration':
                name, value = fields(item, 'pattern', 'value')
                if name is not None and name.type == 'identifier':
                    wakers.discard(name.text)
                    guards.append((name.text, acquisition(value)))
                    if method(value)[1] == b'waker':
                        wakers.add(name.text)
            elif (name := release(item)) is not None:
                for index in range(len(guards) - 1, -1, -1):
                    if guards[index][0] == name:
                        guards[index] = (name, False)
                        break
        return
    if guards and node.type == 'call_expression':
        receiver, name, _ = method(node)
        if name in (b'wake', b'wake_by_ref') or (
            visible and name in (b'clone', b'clone_from') and receiver is not None and
            (receiver.text in wakers or method(receiver)[1] == b'waker')
        ):
            if live := next((binding for binding, held in reversed(guards) if held), None):
                yield node, 'guarded-waker', (
                    f'Waker code can re-enter with `{live.decode()}` held; move the call after unlocking'
                )
    for child in children(node):
        yield from callbacks(child, guards, wakers, visible)


def interrupted(node):
    return (node is not None and node.type == 'scoped_identifier' and
            leaf(node) == b'Interrupted' and leaf(fields(node, 'path')[0]) == b'ErrorKind')


def unearned_success(node):
    pattern, value = fields(node, 'pattern', 'value')
    if pattern is None or b'Interrupted' not in pattern.text:
        return False
    condition, = fields(pattern, 'condition')
    left, op, right = fields(condition, 'left', 'operator', 'right')
    if not (any(interrupted(part) for part in children(pattern)) or
            (op is not None and op.type == '==' and (interrupted(left) or interrupted(right)))):
        return False
    # Only an immediate result: a block that retries before returning Ok is legitimate.
    while value is not None and value.type in ('block', 'return_expression', 'expression_statement'):
        items = children(value)
        value = items[0] if len(items) == 1 else None
    function, args = fields(value, 'function', 'arguments')
    if leaf(function) == b'Ready' and len(children(args)) == 1:
        function, = fields(children(args)[0], 'function')
    return leaf(function) == b'Ok'


def inspect(node):
    if node.type in ('macro_definition', 'macro_invocation', 'token_tree'):
        return
    if node.is_error or node.is_missing:
        yield node, 'unparsed-source', 'cannot check this Rust syntax; fix it or update the pinned grammar'
        return
    if node.type == 'function_item':
        parameters, body = fields(node, 'parameters', 'body')
        text = body.text if body is not None else b''
        if b'lock' in text and (b'wake' in text or b'clone' in text):
            wakers = set()
            for param in children(parameters):
                name, ty = fields(param, 'pattern', 'type')
                if ty is not None and ty.type == 'reference_type':
                    ty, = fields(ty, 'type')
                if name is not None and leaf(ty) == b'Waker':
                    wakers.add(name.text)
            # Private clones may consume internal scheduler wakers; callers are not resolved here.
            visible = any(child.type == 'visibility_modifier' for child in children(node))
            yield from callbacks(body, [], wakers, visible)
    elif node.type == 'match_arm' and unearned_success(node):
        yield node, 'interrupted-success', 'Interrupted is not progress; retry within the same budget or propagate the error'
    tests = False
    # Valid punctuation cannot contain a rule, but missing punctuation is a syntax error.
    for child in node.children if node.has_error else node.named_children:
        if child.is_extra and not child.is_error:
            continue
        if child.type == 'attribute_item':
            tests |= bool(re.fullmatch(rb'#\[\s*(?:test|cfg\s*\(\s*test\s*\))\s*\]', child.text))
        else:
            if not tests:
                yield from inspect(child)
            tests = False


def diagnostics(path):
    text = path.read_bytes()
    if b'Interrupted' not in text and not (b'lock' in text and (b'wake' in text or b'Waker' in text)):
        return
    hits = ((node.start_point.row + 1, rule, message)
            for node, rule, message in inspect(PARSER.parse(text).root_node))
    yield from sorted(hits)


def output_preflight(root):
    """Find HTTP/1 Core routes that can succeed without sending any bytes."""
    def walk(node):
        yield node
        for child in children(node):
            if child.type not in ('macro_definition', 'macro_invocation'):
                yield from walk(child)

    def self_field(node, expected):
        base, name = fields(node, 'value', 'field')
        return base is not None and base.type == 'self' and leaf(name) == expected

    for impl in walk(root):
        ty, methods = fields(impl, 'type', 'body')
        if impl.type != 'impl_item' or ty is None or ty.text.split(b'<', 1)[0] != b'Core':
            continue
        for item in children(methods):
            body, = fields(item, 'body')
            checked = False
            for statement in children(body):
                expr = children(statement)[0] if statement.type == 'expression_statement' else statement
                condition, on_true = fields(expr, 'condition', 'consequence')
                receiver, call, _ = method(condition)
                exits = children(on_true)
                if len(exits) == 1 and exits[0].type == 'expression_statement':
                    exits = children(exits[0])
                if (expr.type == 'if_expression' and self_field(receiver, b'io')
                        and call == b'is_broken' and len(exits) == 1 and exits[0].type == 'return_expression'
                        and any(leaf(fields(n, 'function')[0]) == b'Err' for n in children(exits[0]))):
                    checked = True
                # The debit/finish state machine accounts for logical lengths, not committed output.
                for node in walk(expr):
                    rx, name, _ = method(node)
                    if self_field(rx, b'sending') and name in (b'debit', b'finish'):
                        yield node.start_point.row + 1, checked
                if any(node.type == 'await_expression' for node in walk(expr)):
                    # An await invalidates the observation, unless the transport itself
                    # confirmed completion and the caller propagated its error.
                    awaited = children(expr) if expr.type == 'try_expression' else []
                    sent = children(awaited[0]) if len(awaited) == 1 and awaited[0].type == 'await_expression' else []
                    rx, name, _ = method(sent[0] if len(sent) == 1 else None)
                    checked = self_field(rx, b'io') and name in (b'send', b'flush')


def http_output(paths, level):
    result = 0
    for path in paths:
        root = PARSER.parse(path.read_bytes()).root_node
        reports = list(output_preflight(root))
        if root.has_error:
            print(f'{path}: inconclusive: source did not parse')
            status = 2
        elif not reports:
            print(f'{path}: not found: no HTTP/1 output route')
            status = 2
        else:
            status = 0
            for line, checked in reports:
                if checked:
                    print(f'{path}:{line}: pass: transport checked before inspecting logical output state')
                else:
                    print(f'{path}:{line}: over: logical length can succeed without a wire receipt; '
                          'reject an interrupted transport before the no-output route')
                    status = 1
        result = max(result, status)
    return result if level == 'deny' else 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('paths', nargs='*', type=Path, help='Rust files (default: crates/*/src)')
    parser.add_argument('--http-output', choices=('allow', 'warn', 'deny'), default='allow',
                        help='check the experimental HTTP/1 cancellation preflight (default: allow)')
    args = parser.parse_args()
    if args.http_output != 'allow':
        return http_output(args.paths or [Path('crates/ritsu-http/src/server.rs')], args.http_output)
    paths = args.paths or sorted(Path('crates').glob('*/src/**/*.rs'))
    if not paths:
        parser.error('run from the repository root or provide Rust paths')
    failed = False
    for path in paths:
        for line, rule, message in diagnostics(path):
            print(f'{path}:{line}: {rule}: {message}')
            failed = True
    return int(failed)


if __name__ == '__main__':
    raise SystemExit(main())
