"""Guard ordered admission and delivery against source changes."""
import runpy
from pathlib import Path

helpers = runpy.run_path(str(Path(__file__).with_name("future-cuts.py")))
compact, body, source = helpers["compact"], helpers["body"], helpers["source"]


def exact(section, signature, expected):
    if body(section, signature) != compact(expected):
        raise ValueError(f"review ordered set projection at {signature}")


def check(text):
    children = body(text, "impl<F> FutureSet<F>")
    exact(children, "fn len(", "self.children.len()")
    exact(children, "fn first_key(", "self.children.first_key_value().map(|(key,_)|Key(*key))")
    exact(body(text, "impl<T> Member<T>"), "fn release(", "self.0.take().unwrap()")
    ordered = body(text, "impl<F: Future> OrderedSet<F>")
    exact(ordered, "fn new(", """
        Self {active:FutureSet::new(),done:BTreeMap::new(),limit,}
    """)
    exact(ordered, "fn len(", "self.active.len()+self.done.len()")
    exact(ordered, "fn is_full(", "self.len()>=self.limit.get()")
    exact(ordered, "fn try_push(", """
        if self.is_full(){return Err(future);}
        self.active.push(future);
        Ok(())
    """)
    exact(ordered, "fn next(", "wait_next(self,|set|&set.active.queue,Self::poll_next).await")
    exact(ordered, "fn poll_next(", """
        loop {
            if let Some(oldest)=self.done.first_entry() {
                if self.active.first_key().is_none_or(|k|*oldest.key()<k) {
                    return Poll::Ready(Some(oldest.remove().release()));
                }
            }
            match self.active.poll_next_with_key(cx) {
                Poll::Pending=>return Poll::Pending,
                Poll::Ready(None)=>return Poll::Ready(None),
                Poll::Ready(Some((key,output)))=>{
                    self.done.insert(key,Member(Some(output)));
                }
            }
        }
    """)


if __name__ == "__main__":
    original = source("crates/ritsu/src/future/set.rs")
    check(original)
    changes = [
        ("|set|&set.active.queue", "|set|&set.queue"),
        ("self.children.first_key_value()", "self.children.last_key_value()"),
        ("+self.done.len()", ""),
        ("self.len()>=self.limit.get()", "self.len()>self.limit.get()"),
        ("ifself.is_full()", "iffalse"),
        ("self.done.first_entry()", "self.done.last_entry()"),
        ("*oldest.key()<k", "*oldest.key()>k"),
        ("returnPoll::Ready(Some(oldest.remove().release()))", "returnPoll::Ready(None)"),
        ("self.done.insert(key,Member(Some(output)))", "drop(output)"),
        ("Poll::Pending=>returnPoll::Pending,", "Poll::Pending=>returnPoll::Ready(None),"),
        ("Poll::Ready(None)=>returnPoll::Ready(None),", "Poll::Ready(None)=>returnPoll::Pending,"),
    ]
    for old, new in changes:
        if original.count(old) != 1:
            raise ValueError(f"ambiguous ordered set mutation: {old}")
        try:
            check(original.replace(old, new))
        except ValueError:
            continue
        raise ValueError(f"accepted ordered set mutation: {old}")
    print(f"Ordered set cuts matched, {len(changes)} mutations rejected")
