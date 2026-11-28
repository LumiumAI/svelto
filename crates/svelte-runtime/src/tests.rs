use super::*;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

fn assert_copy<T: Copy>() {}

#[test]
fn signals_are_copy_borrowable_and_reactive_for_non_copy_values() {
    assert_copy::<Signal<String>>();
    let rt = Runtime::new(MockDomBackend::new());
    let signal = rt.signal(String::from("first"));
    let copied = signal;
    let other = rt.signal(0);
    let runs = Rc::new(Cell::new(0));
    let effect_runs = Rc::clone(&runs);

    let _effect = rt.effect(move || {
        effect_runs.set(effect_runs.get() + 1);
        copied.with(|value| other.set(value.len() as i32));
    });

    assert_eq!(runs.get(), 1);
    assert_eq!(other.get(), 5);
    copied.with(|value| assert_eq!(value, "first"));
    copied.set(String::from("second"));
    assert_eq!(runs.get(), 2);
    assert_eq!(other.get(), 6);
    copied.update(|value| value.push('!'));
    assert_eq!(copied.get(), "second!");
    assert_eq!(runs.get(), 3);
}

#[test]
fn derived_values_are_lazy_memoized_and_transitively_invalidated() {
    let rt = Runtime::new(MockDomBackend::new());
    let count = rt.signal(2);
    let computations = Rc::new(Cell::new(0));
    let compute_count = Rc::clone(&computations);
    let doubled = rt.derived(move || {
        compute_count.set(compute_count.get() + 1);
        count.get() * 2
    });
    let plus_one = rt.derived(move || doubled.get() + 1);
    let observed = Rc::new(RefCell::new(Vec::new()));
    let effect_values = Rc::clone(&observed);

    let _effect = rt.effect(move || {
        effect_values.borrow_mut().push(plus_one.get());
    });

    assert_eq!(computations.get(), 1);
    assert_eq!(doubled.get(), 4);
    assert_eq!(doubled.get(), 4);
    assert_eq!(computations.get(), 1);
    assert_eq!(&*observed.borrow(), &[5]);

    count.set(5);
    assert_eq!(computations.get(), 2);
    assert_eq!(plus_one.get(), 11);
    assert_eq!(&*observed.borrow(), &[5, 11]);
}

#[test]
fn derived_values_switch_dynamic_dependencies() {
    let rt = Runtime::new(MockDomBackend::new());
    let choose_left = rt.signal(true);
    let left = rt.signal(10);
    let right = rt.signal(20);
    let selected = rt.derived(move || {
        if choose_left.get() {
            left.get()
        } else {
            right.get()
        }
    });
    let seen = Rc::new(RefCell::new(Vec::new()));
    let values = Rc::clone(&seen);
    let _effect = rt.effect(move || values.borrow_mut().push(selected.get()));

    left.set(11);
    right.set(21);
    assert_eq!(&*seen.borrow(), &[10, 11]);
    choose_left.set(false);
    right.set(22);
    left.set(12);
    assert_eq!(&*seen.borrow(), &[10, 11, 21, 22]);
}

#[test]
fn nested_batches_flush_once_at_the_outer_boundary() {
    let rt = Runtime::new(MockDomBackend::new());
    let left = rt.signal(0);
    let right = rt.signal(0);
    let runs = Rc::new(Cell::new(0));
    let effect_runs = Rc::clone(&runs);
    let _effect = rt.effect(move || {
        let _ = (left.get(), right.get());
        effect_runs.set(effect_runs.get() + 1);
    });

    rt.batch(|| {
        left.set(1);
        rt.batch(|| {
            left.set(2);
            right.set(3);
        });
        assert_eq!(runs.get(), 1);
        rt.flush();
        assert_eq!(runs.get(), 1);
        right.set(4);
    });

    assert_eq!(runs.get(), 2);
    assert_eq!((left.get(), right.get()), (2, 4));
}

#[test]
fn effects_run_teardown_before_rerun_and_on_manual_disposal() {
    let rt = Runtime::new(MockDomBackend::new());
    let trigger = rt.signal(0);
    let log = Rc::new(RefCell::new(Vec::new()));
    let effect_log = Rc::clone(&log);
    let effect = rt.effect(move || {
        let value = trigger.get();
        effect_log.borrow_mut().push(format!("run {value}"));
        let cleanup_log = Rc::clone(&effect_log);
        Some(move || cleanup_log.borrow_mut().push(format!("cleanup {value}")))
    });

    assert_eq!(&*log.borrow(), &["run 0"]);
    trigger.set(1);
    assert_eq!(&*log.borrow(), &["run 0", "cleanup 0", "run 1"]);
    effect.dispose();
    effect.dispose();
    assert_eq!(
        &*log.borrow(),
        &["run 0", "cleanup 0", "run 1", "cleanup 1"]
    );
    trigger.set(2);
    assert_eq!(log.borrow().len(), 4);
    assert!(!effect.is_valid());
}

#[test]
fn disposing_a_scope_cascades_and_invalidates_copied_handles() {
    let rt = Runtime::new(MockDomBackend::new());
    let parent = rt.scope();
    let child = parent.run(&rt, || rt.scope());
    let signal = child.run(&rt, || rt.signal(String::from("owned")));
    let copied = signal;
    let derived = child.run(&rt, || {
        rt.derived(move || format!("{} derived", copied.get()))
    });
    let cleanups = Rc::new(Cell::new(0));
    let cleanup_count = Rc::clone(&cleanups);
    let effect = child.run(&rt, || {
        rt.effect(move || {
            let _ = signal.get();
            let teardown_count = Rc::clone(&cleanup_count);
            Some(move || teardown_count.set(teardown_count.get() + 1))
        })
    });
    let grandchild = child.run(&rt, || rt.scope());
    let grandchild_signal = grandchild.run(&rt, || rt.signal(7));

    parent.dispose();
    assert!(!parent.is_valid());
    assert!(!child.is_valid());
    assert!(!grandchild.is_valid());
    assert!(!signal.is_valid());
    assert!(!derived.is_valid());
    assert!(!effect.is_valid());
    assert!(!grandchild_signal.is_valid());
    assert_eq!(cleanups.get(), 1);
    assert_eq!(signal.try_get(), None);
    assert_eq!(derived.try_get(), None);

    let called = Rc::new(Cell::new(false));
    let update_called = Rc::clone(&called);
    signal.update(|_| update_called.set(true));
    signal.set(String::from("ignored"));
    assert!(!called.get());
    assert!(catch_unwind(AssertUnwindSafe(|| signal.get())).is_err());
    assert!(catch_unwind(AssertUnwindSafe(|| derived.get())).is_err());

    let replacement = rt.scope();
    assert_ne!(replacement.id(), child.id());
}

#[test]
fn runtime_clones_share_state_backend_and_disposal() {
    let rt = Runtime::new(MockDomBackend::new());
    let clone = rt.clone();
    let signal = rt.signal(1);
    let runs = Rc::new(Cell::new(0));
    let effect_runs = Rc::clone(&runs);
    let effect = clone.effect(move || {
        let _ = signal.get();
        effect_runs.set(effect_runs.get() + 1);
    });
    let node = clone.create_element("main");
    clone.append_child(rt.with_backend(|backend| backend.root()), node);
    clone.own_node(node);

    signal.set(2);
    assert_eq!(runs.get(), 2);
    rt.with_backend(|backend| assert_eq!(backend.children(backend.root()), &[node]));

    clone.dispose();
    assert!(!effect.is_valid());
    assert!(!signal.is_valid());
    rt.with_backend(|backend| {
        assert_eq!(backend.parent(node), None);
        backend.assert_clean();
    });
}

#[test]
fn handles_from_a_dropped_runtime_fail_safely() {
    let signal = {
        let rt = Runtime::new(MockDomBackend::new());
        let signal = rt.signal(42);
        let effect = rt.effect(move || {
            let _ = signal.get();
        });
        assert!(signal.is_valid());
        assert!(effect.is_valid());
        signal
    };
    assert!(!signal.is_valid());
    assert_eq!(signal.try_get(), None);
    signal.set(9);
    signal.update(|value| *value = 10);
    assert!(catch_unwind(AssertUnwindSafe(|| signal.get())).is_err());
}

#[test]
fn if_regions_clean_up_branches_listeners_styles_and_effects() {
    let rt = Runtime::new(MockDomBackend::new());
    let root = rt.root_scope();
    let show = rt.signal(true);
    let last_branch = Rc::new(RefCell::new(None::<Signal<i32>>));
    let captured_branch = Rc::clone(&last_branch);
    let clicks = Rc::new(Cell::new(0));
    let click_count = Rc::clone(&clicks);

    let parent = rt.with_backend(|backend| backend.root());
    let anchor = rt.create_anchor();
    rt.append_child(parent, anchor);
    rt.own_node(anchor);
    let (parent, anchor) = rt.with_backend(|backend| {
        let parent = backend.root();
        let anchor = *backend.children(parent).last().expect("anchor");
        (parent, anchor)
    });
    let region = rt.render_if(
        parent,
        anchor,
        move || show.get(),
        move |scope, rt| {
            let element = rt.create_element("button");
            let text = rt.create_text("");
            rt.append_child(element, text);
            rt.own_node(element);
            rt.inject_stylesheet("branch", ".active { color: red; }");
            let listener_clicks = Rc::clone(&click_count);
            rt.add_event_listener(
                element,
                "click",
                Box::new(move |_| listener_clicks.set(listener_clicks.get() + 1)),
            );
            let branch_state = rt.signal(0);
            *captured_branch.borrow_mut() = Some(branch_state);
            let effect = rt.effect_with(move |rt| {
                let value = branch_state.get();
                rt.set_text(text, &format!("branch {value}"));
                None
            });
            assert_eq!(effect.runtime_id(), scope.runtime_id());
            vec![element]
        },
    );

    let first = rt.with_backend(|backend| {
        let children = backend.children(parent);
        assert_eq!(children.len(), 2);
        assert_eq!(backend.tag(children[0]), Some("button"));
        assert_eq!(backend.text_content(children[0]), "branch 0");
        assert_eq!(backend.listener_count(children[0]), 1);
        assert_eq!(
            backend.stylesheet("branch"),
            Some(".active { color: red; }")
        );
        children[0]
    });
    rt.dispatch_event(first, "click");
    assert_eq!(clicks.get(), 1);

    show.set(false);
    assert!(region.is_valid());
    assert!(!last_branch.borrow().unwrap().is_valid());
    rt.with_backend(|backend| {
        assert_eq!(backend.children(parent), &[anchor]);
        assert_eq!(backend.listener_count(first), 0);
        assert_eq!(backend.stylesheet_count(), 0);
        assert_eq!(backend.parent(first), None);
    });

    show.set(true);
    let second = rt.with_backend(|backend| backend.children(parent)[0]);
    assert_ne!(first, second);
    assert!(last_branch.borrow().unwrap().is_valid());
    region.dispose();
    rt.with_backend(|backend| {
        assert_eq!(backend.children(parent), &[anchor]);
        assert_eq!(backend.listener_count(second), 0);
        assert_eq!(backend.stylesheet_count(), 0);
    });
    root.dispose();
    rt.with_backend(|backend| backend.assert_clean());
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Item {
    id: u32,
    value: String,
}

struct CapturedItem {
    node: MockNode,
    scope: Scope,
    item: Signal<Item>,
    index: Signal<usize>,
}

struct CapturedPosition<T: 'static> {
    node: MockNode,
    scope: Scope,
    item: Signal<T>,
    index: Signal<usize>,
}

#[test]
fn keyed_each_preserves_identity_and_updates_item_and_index_signals() {
    assert_copy::<EachItem<Item>>();
    let rt = Runtime::new(MockDomBackend::new());
    let items = rt.signal(vec![
        Item {
            id: 1,
            value: "a".into(),
        },
        Item {
            id: 2,
            value: "b".into(),
        },
        Item {
            id: 3,
            value: "c".into(),
        },
    ]);
    let parent = rt.with_backend(|backend| backend.root());
    let anchor = rt.create_anchor();
    rt.append_child(parent, anchor);
    let captured = Rc::new(RefCell::new(HashMap::<u32, CapturedItem>::new()));
    let capture = Rc::clone(&captured);
    let region = rt.render_keyed_each(
        parent,
        anchor,
        move || items.get(),
        |item: &Item| item.id,
        move |scope, rt, handles| {
            let current = handles.get_item();
            let element = rt.create_element("div");
            let text = rt.create_text("");
            rt.append_child(element, text);
            capture.borrow_mut().insert(
                current.id,
                CapturedItem {
                    node: element,
                    scope,
                    item: handles.item(),
                    index: handles.index(),
                },
            );
            rt.effect_with(move |rt| {
                let item = handles.item().get();
                let index = handles.index().get();
                rt.set_text(text, &format!("{}:{}:{index}", item.id, item.value));
                None
            });
            vec![element]
        },
        None::<fn(Scope, &Runtime<MockDomBackend>) -> Vec<MockNode>>,
    );

    let original = captured.borrow();
    let first_nodes = [original[&1].node, original[&2].node, original[&3].node];
    let first_scopes = [original[&1].scope, original[&2].scope, original[&3].scope];
    drop(original);

    items.set(vec![
        Item {
            id: 2,
            value: "b".into(),
        },
        Item {
            id: 3,
            value: "c".into(),
        },
        Item {
            id: 1,
            value: "a".into(),
        },
    ]);
    {
        let captured = captured.borrow();
        assert_eq!(captured[&1].node, first_nodes[0]);
        assert_eq!(captured[&2].node, first_nodes[1]);
        assert_eq!(captured[&3].node, first_nodes[2]);
        assert_eq!(captured[&1].scope, first_scopes[0]);
        assert_eq!(captured[&2].scope, first_scopes[1]);
        assert_eq!(captured[&3].scope, first_scopes[2]);
        assert_eq!(captured[&1].index.get(), 2);
        assert_eq!(captured[&2].index.get(), 0);
        assert_eq!(captured[&3].index.get(), 1);
    }
    rt.with_backend(|backend| {
        assert_eq!(
            backend.children(parent),
            &[first_nodes[1], first_nodes[2], first_nodes[0], anchor]
        );
        assert_eq!(backend.text_content(first_nodes[0]), "1:a:2");
        assert_eq!(backend.text_content(first_nodes[1]), "2:b:0");
        assert!(
            backend
                .operations()
                .iter()
                .any(|operation| matches!(operation, MockOperation::InsertBefore { .. }))
        );
    });

    items.set(vec![
        Item {
            id: 2,
            value: "b".into(),
        },
        Item {
            id: 1,
            value: "updated".into(),
        },
    ]);
    {
        let captured = captured.borrow();
        assert_eq!(captured[&1].node, first_nodes[0]);
        assert_eq!(captured[&1].item.get().value, "updated");
        assert!(!captured[&3].scope.is_valid());
    }
    rt.with_backend(|backend| {
        assert_eq!(
            backend.children(parent),
            &[first_nodes[1], first_nodes[0], anchor]
        );
        assert_eq!(backend.text_content(first_nodes[0]), "1:updated:1");
        assert_eq!(backend.parent(first_nodes[2]), None);
    });

    region.dispose();
    let captured = captured.borrow();
    assert!(!captured[&1].scope.is_valid());
    assert!(!captured[&2].scope.is_valid());
    drop(captured);
    rt.with_backend(|backend| {
        assert_eq!(backend.children(parent), &[anchor]);
        assert_eq!(backend.parent(first_nodes[0]), None);
        assert_eq!(backend.parent(first_nodes[1]), None);
    });
}

#[test]
fn unkeyed_each_reuses_blocks_by_position_and_disposes_the_tail() {
    let rt = Runtime::new(MockDomBackend::new());
    let items = rt.signal(vec!["a".to_owned(), "b".to_owned()]);
    let parent = rt.with_backend(|backend| backend.root());
    let anchor = rt.create_anchor();
    rt.append_child(parent, anchor);
    let captured = Rc::new(RefCell::new(Vec::<CapturedPosition<String>>::new()));
    let capture = Rc::clone(&captured);
    let region = rt.render_each(
        parent,
        anchor,
        move || items.get(),
        move |scope, rt, handles| {
            let element = rt.create_element("span");
            let text = rt.create_text("");
            rt.append_child(element, text);
            capture.borrow_mut().push(CapturedPosition {
                node: element,
                scope,
                item: handles.item(),
                index: handles.index(),
            });
            rt.effect_with(move |rt| {
                let item = handles.item().get();
                let index = handles.index().get();
                rt.set_text(text, &format!("{item}:{index}"));
                None
            });
            vec![element]
        },
        None::<fn(Scope, &Runtime<MockDomBackend>) -> Vec<MockNode>>,
    );

    let (first, second) = {
        let captured = captured.borrow();
        (captured[0].node, captured[1].node)
    };
    items.set(vec!["x".to_owned(), "y".to_owned(), "z".to_owned()]);
    let third = captured.borrow()[2].node;
    assert_eq!(captured.borrow()[0].node, first);
    assert_eq!(captured.borrow()[1].node, second);
    assert_eq!(captured.borrow()[0].item.get(), "x");
    assert_eq!(captured.borrow()[0].index.get(), 0);
    rt.with_backend(|backend| {
        assert_eq!(backend.children(parent), &[first, second, third, anchor]);
        assert_eq!(backend.text_content(first), "x:0");
        assert_eq!(backend.text_content(second), "y:1");
        assert_eq!(backend.text_content(third), "z:2");
    });

    items.set(vec!["tail".to_owned()]);
    assert_eq!(captured.borrow()[0].node, first);
    assert!(!captured.borrow()[1].scope.is_valid());
    assert!(!captured.borrow()[2].scope.is_valid());
    rt.with_backend(|backend| {
        assert_eq!(backend.children(parent), &[first, anchor]);
        assert_eq!(backend.text_content(first), "tail:0");
        assert_eq!(backend.parent(second), None);
        assert_eq!(backend.parent(third), None);
    });
    region.dispose();
    rt.with_backend(|backend| assert_eq!(backend.children(parent), &[anchor]));
}

#[test]
fn each_empty_fallback_has_its_own_stable_scope_until_items_return() {
    let rt = Runtime::new(MockDomBackend::new());
    let items = rt.signal(Vec::<i32>::new());
    let parent = rt.with_backend(|backend| backend.root());
    let anchor = rt.create_anchor();
    rt.append_child(parent, anchor);
    let fallback = Rc::new(RefCell::new(None::<(Scope, MockNode)>));
    let capture = Rc::clone(&fallback);
    let region = rt.render_each(
        parent,
        anchor,
        move || items.get(),
        |_scope, rt, handles| {
            let node = rt.create_element("li");
            let text = rt.create_text("");
            rt.append_child(node, text);
            rt.effect_with(move |rt| {
                rt.set_text(text, &handles.item().get().to_string());
                None
            });
            vec![node]
        },
        Some(move |scope, rt: &Runtime<MockDomBackend>| {
            let node = rt.create_element("empty");
            rt.append_child(node, rt.create_text("no items"));
            *capture.borrow_mut() = Some((scope, node));
            vec![node]
        }),
    );

    let (first_scope, first_node) = fallback.borrow().unwrap();
    items.set(Vec::new());
    assert_eq!(fallback.borrow().unwrap().0, first_scope);
    assert_eq!(fallback.borrow().unwrap().1, first_node);

    items.set(vec![7]);
    assert!(!first_scope.is_valid());
    assert_eq!(fallback.borrow().as_ref().unwrap().0, first_scope);
    rt.with_backend(|backend| {
        assert_eq!(backend.parent(first_node), None);
        assert_eq!(backend.children(parent).len(), 2);
        assert_eq!(backend.text_content(backend.children(parent)[0]), "7");
    });

    items.set(Vec::new());
    let (second_scope, second_node) = fallback.borrow().unwrap();
    assert!(second_scope.is_valid());
    assert_ne!(second_scope, first_scope);
    assert_ne!(second_node, first_node);
    region.dispose();
    assert!(!second_scope.is_valid());
    rt.with_backend(|backend| {
        assert_eq!(backend.children(parent), &[anchor]);
        assert_eq!(backend.parent(second_node), None);
    });
}

#[test]
fn event_listeners_batch_writes_and_are_removed_with_their_scope() {
    let rt = Runtime::new(MockDomBackend::new());
    let scope = rt.scope();
    let (count, doubled) = scope.run(&rt, || {
        let count = rt.signal(0);
        let doubled = rt.derived(move || count.get() * 2);
        (count, doubled)
    });
    let runs = Rc::new(Cell::new(0));
    let effect_runs = Rc::clone(&runs);
    let button = scope.run(&rt, || {
        let button = rt.create_element("button");
        let text = rt.create_text("");
        rt.append_child(button, text);
        rt.append_child(rt.with_backend(|backend| backend.root()), button);
        rt.own_node(button);
        rt.effect_with(move |rt| {
            let value = count.get();
            let _ = doubled.get();
            rt.set_text(text, &format!("{value}"));
            effect_runs.set(effect_runs.get() + 1);
            None
        });
        button
    });
    scope.run(&rt, || {
        rt.add_event_listener(
            button,
            "click",
            Box::new(move |event| {
                assert_eq!(event.target, button);
                assert_eq!(event.name, "click");
                count.update(|value| *value += 1);
                count.update(|value| *value += 2);
            }),
        );
    });

    assert_eq!(runs.get(), 1);
    rt.dispatch_event(button, "click");
    assert_eq!(count.get(), 3);
    assert_eq!(runs.get(), 2);
    rt.with_backend(|backend| assert_eq!(backend.text_content(button), "3"));
    rt.dispatch_event(button, "click");
    assert_eq!(count.get(), 6);
    assert_eq!(runs.get(), 3);

    scope.dispose();
    assert!(!count.is_valid());
    rt.with_backend(|backend| {
        assert_eq!(backend.listener_count(button), 0);
        assert_eq!(backend.parent(button), None);
        assert_eq!(backend.children(backend.root()).len(), 0);
    });
    count.set(100);
    assert_eq!(runs.get(), 3);
}

#[test]
fn low_level_mock_dispatch_coalesces_handlers_until_explicit_flush() {
    let rt = Runtime::new(MockDomBackend::new());
    let count = rt.signal(0);
    let runs = Rc::new(Cell::new(0));
    let effect_runs = Rc::clone(&runs);
    let _effect = rt.effect(move || {
        let _ = count.get();
        effect_runs.set(effect_runs.get() + 1);
    });
    let button = rt.create_element("button");
    rt.add_event_listener(
        button,
        "click",
        Box::new(move |_| count.update(|value| *value += 1)),
    );
    rt.add_event_listener(
        button,
        "click",
        Box::new(move |_| count.update(|value| *value += 10)),
    );

    rt.with_backend(|backend| backend.dispatch(button, "click"));
    assert_eq!(count.get(), 11);
    assert_eq!(runs.get(), 1);
    rt.flush();
    assert_eq!(runs.get(), 2);
}

#[test]
fn scope_owned_nodes_comments_attributes_classes_and_styles_are_cleaned_up() {
    let rt = Runtime::new(MockDomBackend::new());
    let scope = rt.scope();
    let parent = rt.with_backend(|backend| backend.root());
    let element = scope.run(&rt, || {
        let element = rt.create_element("div");
        rt.set_attr(element, "id", "main");
        rt.set_attr(element, "class", "one two");
        rt.toggle_class(element, "active", true);
        rt.toggle_class(element, "two", false);
        let text = rt.create_text("hello");
        let comment = rt.create_comment();
        rt.append_child(element, text);
        rt.append_child(element, comment);
        rt.append_child(parent, element);
        rt.own_node(element);
        rt.inject_stylesheet("component", ".one { display: block; }");
        element
    });

    rt.with_backend(|backend| {
        assert_eq!(backend.tag(element), Some("div"));
        assert_eq!(backend.attributes(element).get("id").map(String::as_str), Some("main"));
        assert!(backend.classes(element).contains("active"));
        assert!(!backend.classes(element).contains("two"));
        assert_eq!(backend.text_content(element), "hello");
        assert_eq!(backend.stylesheet("component"), Some(".one { display: block; }"));
        assert_eq!(
            backend.snapshot(),
            "root\n  <div class=\"active one\" id=\"main\">\n    text \"hello\"\n    comment \"\"\n  </div>\n"
        );
        assert!(backend.snapshot_with_ids().contains("#1 "));
    });

    scope.dispose();
    rt.with_backend(|backend| {
        assert_eq!(backend.parent(element), None);
        assert_eq!(backend.stylesheet_count(), 0);
        backend.assert_clean();
        assert!(
            backend
                .operations()
                .iter()
                .any(|operation| matches!(operation, MockOperation::CreateComment { .. }))
        );
        assert!(
            backend
                .operations()
                .contains(&MockOperation::RemoveStylesheet {
                    id: "component".into()
                })
        );
    });
}

#[test]
fn untrack_prevents_reads_from_joining_the_enclosing_effect() {
    let rt = Runtime::new(MockDomBackend::new());
    let tracked = rt.signal(1);
    let untracked = rt.signal(10);
    let runs = Rc::new(Cell::new(0));
    let effect_runs = Rc::clone(&runs);
    let _effect = rt.effect_with(move |rt| {
        let _ = tracked.get();
        rt.untrack(|| {
            let _ = untracked.get();
        });
        effect_runs.set(effect_runs.get() + 1);
        None
    });

    untracked.set(11);
    assert_eq!(runs.get(), 1);
    tracked.set(2);
    assert_eq!(runs.get(), 2);
}
