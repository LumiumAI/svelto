import { afterEach, describe, expect, it, vi } from "vitest";
import { DomBridge } from "../src/dom-bridge";
import { SveltoLuaRuntime } from "../src/runtime";

const runtimes: SveltoLuaRuntime[] = [];

afterEach(() => {
  for (const runtime of runtimes.splice(0).reverse()) runtime.dispose();
  document.body.replaceChildren();
  document.head.querySelectorAll("[data-svelto-style]").forEach((style) => style.remove());
});

describe("Fengari svelto runtime", () => {
  it("creates detached DOM nodes and manages attrs, classes, listeners, and styles", () => {
    const host = document.createElement("div");
    const dispatch = vi.fn();
    const dom = new DomBridge(host, dispatch);
    const button = dom.createElement("button");
    const text = dom.createText("before");

    expect(dom.node(button).parentNode).toBeNull();
    expect(dom.node(text).parentNode).toBeNull();
    dom.setAttr(button, "title", "hello");
    dom.setAttr(button, "hidden", null);
    dom.setClass(button, "base", "active");
    dom.toggleClass(button, "selected", true);
    dom.append(button, text);
    dom.setText(text, "after");
    dom.listen(button, "click", 1);
    dom.element(button).click();
    dom.unlisten(button, "click");
    dom.element(button).click();
    dom.injectStyle("test", ".base { color: red; }");

    expect(dom.element(button).outerHTML).toBe(
      '<button title="hello" class="base active selected">after</button>',
    );
    expect(dispatch).toHaveBeenCalledTimes(1);
    expect(document.head.querySelector('[data-svelto-style="test"]')).not.toBeNull();
    dom.removeStyle("test");
    dom.remove(button);
    expect(() => dom.node(button)).toThrow(/Unknown svelto DOM node/);
    dom.dispose();
  });

  it("runs derived effects synchronously and batches JS-dispatched Lua events", () => {
    const { host, button, errors } = mount(`
      local M = {}
      function M.mount(svelto, parent, props)
        local scope = svelto.root_scope()
        local count = svelto.state(0)
        local doubled = svelto.derived(function() return count:get() * 2 end)
        local runs = 0
        local button = svelto.element("button", { type = "button" })
        local count_text = svelto.text("")
        local doubled_text = svelto.text("")
        svelto.append(button, count_text)
        svelto.append(button, doubled_text)
        svelto.render_text(count_text, function()
          runs = runs + 1
          svelto.attr(button, "data-runs", runs)
          return count:get()
        end)
        svelto.render_text(doubled_text, function() return doubled:get() end)
        svelto.render_attr(button, "data-value", function()
          if count:get() == 0 then return nil end
          return count:get()
        end)
        svelto.render_class_expr(button, "btn", function()
          if count:get() > 0 then return "hot" end
          return ""
        end)
        svelto.render_class_toggle(button, "active", function() return doubled:get() > 0 end)
        svelto.style(scope, "runtime-test", ".btn { color: red; }")
        svelto.listen(button, "click", function()
          count:set(count:get() + 1)
          count:set(count:get() + 1)
        end)
        local roots = { button }
        svelto.append(parent, button)
        return svelto.component(scope, roots), roots
      end
      return M
    `);

    expect(button.textContent).toBe("00");
    expect(button.dataset.value).toBeUndefined();
    button.click();
    expect(button.textContent).toBe("24");
    expect(button.dataset.runs).toBe("2");
    expect(button.dataset.value).toBe("2");
    expect(button.className).toBe("btn hot active");
    expect(errors).toEqual([]);
    expect(host.querySelector("button")).toBe(button);
    runtimes.at(-1)!.dispose();
    expect(document.head.querySelector('[data-svelto-style="runtime-test"]')).toBeNull();
  });

  it("supports untrack, batching, effect teardown, on_dispose, and stale signals", () => {
    const { host, batch, ignored, errors } = mount(`
      local M = {}
      function M.mount(svelto, parent, props)
        local scope = svelto.root_scope()
        local tracked = svelto.state(0)
        local ignored = svelto.state(0)
        local runs, teardowns = 0, 0
        local output = svelto.element("output")
        local output_text = svelto.text("")
        svelto.append(output, output_text)
        local doubled = svelto.derived(function()
          local value = tracked:get()
          svelto.untrack(function() ignored:get() end)
          return value * 2
        end)
        svelto.effect(function()
          runs = runs + 1
          svelto.set_text(output_text, doubled:get())
          svelto.attr(output, "data-runs", runs)
          return function() teardowns = teardowns + 1 end
        end)
        svelto.on_dispose(function() svelto.attr(output, "data-disposed", "yes") end)
        local batch = svelto.element("button")
        local ignored_button = svelto.element("button")
        svelto.listen(batch, "click", function()
          svelto.batch(function()
            tracked:set(1)
            tracked:set(2)
          end)
        end)
        svelto.listen(ignored_button, "click", function() ignored:set(1) end)
        local roots = { output, batch, ignored_button }
        for _, node in ipairs(roots) do svelto.append(parent, node) end
        return svelto.component(scope, roots), roots
      end
      return M
    `);
    const output = host.querySelector("output")!;

    expect(output.textContent).toBe("0");
    batch.click();
    expect(output.textContent).toBe("4");
    expect(output.dataset.runs).toBe("2");
    ignored.click();
    expect(output.dataset.runs).toBe("2");
    expect(errors).toEqual([]);

    runtimes.at(-1)!.dispose();
    expect(output.dataset.disposed).toBe("yes");
    expect(output.dataset.runs).toBe("2");
    expect(host.childElementCount).toBe(0);
    batch.click();
    expect(errors).toEqual([]);
  });

  it("mounts child component roots inside if regions and disposes child scopes", () => {
    const { host, toggle } = mount(`
      local Child = {}
      function Child.mount(svelto, parent, props)
        local scope = svelto.root_scope()
        local element = svelto.element("span", { class = "child" })
        local text = svelto.text(props.label)
        svelto.append(element, text)
        svelto.on_dispose(function() svelto.attr(element, "data-disposed", "yes") end)
        local roots = { element }
        return svelto.component(scope, roots), roots
      end

      local M = {}
      function M.mount(svelto, parent, props)
        local scope = svelto.root_scope()
        local visible = svelto.state(true)
        local container = svelto.element("div")
        local anchor = svelto.anchor()
        svelto.append(container, anchor)
        svelto.render_if(container, anchor, function() return visible:get() end, function(branch_scope)
          local child, roots = Child.mount(svelto, container, { label = "child" })
          svelto.on_dispose(function() child:dispose() end)
          return child:roots()
        end)
        local toggle = svelto.element("button")
        svelto.listen(toggle, "click", function() visible:set(not visible:get()) end)
        local roots = { container, toggle }
        svelto.append(parent, container)
        svelto.append(parent, toggle)
        return svelto.component(scope, roots), roots
      end
      return M
    `);

    const first = host.querySelector<HTMLElement>(".child")!;
    expect(first.textContent).toBe("child");
    toggle.click();
    expect(host.querySelector(".child")).toBeNull();
    expect(first.dataset.disposed).toBe("yes");
    toggle.click();
    const second = host.querySelector<HTMLElement>(".child")!;
    expect(second).not.toBe(first);
    expect(second.textContent).toBe("child");
  });

  it("reconciles unkeyed each blocks by position with item/index signals and fallback", () => {
    const { host, cycle } = mount(`
      local M = {}
      function M.mount(svelto, parent, props)
        local scope = svelto.root_scope()
        local lists = { { "a", "b" }, { "b", "a", "c" }, {}, { "d" } }
        local position = svelto.state(0)
        local items = svelto.derived(function() return lists[position:get() + 1] end)
        local list = svelto.element("ul")
        local anchor = svelto.anchor()
        svelto.append(list, anchor)
        svelto.render_each(list, anchor, function() return items:get() end, function(item, index, each_scope)
          local row = svelto.element("li")
          local text = svelto.text("")
          svelto.append(row, text)
          svelto.render_text(text, function() return item:get() .. ":" .. index:get() end)
          return { row }
        end, function(fallback_scope)
          local fallback = svelto.element("li", { class = "fallback" })
          svelto.append(fallback, svelto.text("empty"))
          return { fallback }
        end)
        local cycle = svelto.element("button")
        svelto.listen(cycle, "click", function() position:set((position:get() + 1) % #lists) end)
        local roots = { list, cycle }
        svelto.append(parent, list)
        svelto.append(parent, cycle)
        return svelto.component(scope, roots), roots
      end
      return M
    `);
    const rows = () => [...host.querySelectorAll("li:not(.fallback)")];

    expect(rows().map((row) => row.textContent)).toEqual(["a:0", "b:1"]);
    const [a, b] = rows();
    cycle.click();
    expect(rows().slice(0, 2)).toEqual([a, b]);
    expect(rows()).toHaveLength(3);
    expect(rows().map((row) => row.textContent)).toEqual(["b:0", "a:1", "c:2"]);
    cycle.click();
    expect(rows()).toEqual([]);
    expect(host.querySelector(".fallback")?.textContent).toBe("empty");
    cycle.click();
    expect(host.querySelector(".fallback")).toBeNull();
    expect(rows().map((row) => row.textContent)).toEqual(["d:0"]);
  });

  it("moves keyed roots without rebuilding matching item/index scopes", () => {
    const { host, cycle } = mount(`
      local M = {}
      function M.mount(svelto, parent, props)
        local scope = svelto.root_scope()
        local lists = {
          { { id = "a", label = "A" }, { id = "b", label = "B" } },
          { { id = "b", label = "B2" }, { id = "a", label = "A2" }, { id = "c", label = "C" } },
        }
        local position = svelto.state(0)
        local list = svelto.element("ul")
        local anchor = svelto.anchor()
        svelto.append(list, anchor)
        svelto.render_keyed_each(list, anchor, function() return lists[position:get() + 1] end, function(raw)
          return raw.id
        end, function(item, index, each_scope)
          local row = svelto.element("li")
          local text = svelto.text("")
          svelto.attr(row, "data-key", item:get().id)
          svelto.append(row, text)
          svelto.render_text(text, function() return item:get().label .. ":" .. index:get() end)
          return { row }
        end)
        local cycle = svelto.element("button")
        svelto.listen(cycle, "click", function() position:set(1 - position:get()) end)
        local roots = { list, cycle }
        svelto.append(parent, list)
        svelto.append(parent, cycle)
        return svelto.component(scope, roots), roots
      end
      return M
    `);
    const rows = () => [...host.querySelectorAll("li")];

    const [a, b] = rows();
    cycle.click();
    expect(rows()).toEqual([b, a, rows()[2]]);
    expect(rows().map((row) => row.textContent)).toEqual(["B2:0", "A2:1", "C:2"]);
    expect(rows()[2].dataset.key).toBe("c");
  });

  it("rejects duplicate keyed values and reports event errors without escaping dispatch", () => {
    expect(() =>
      mount(`
        local M = {}
        function M.mount(svelto, parent, props)
          local scope = svelto.root_scope()
          local container = svelto.element("div")
          local anchor = svelto.anchor()
          svelto.append(container, anchor)
          svelto.render_keyed_each(container, anchor, function() return { 1, 1 } end, function(value) return value end, function(item, index)
            return { svelto.text(tostring(item:get())) }
          end)
          local roots = { container }
          svelto.append(parent, container)
          return svelto.component(scope, roots), roots
        end
        return M
      `),
    ).toThrow(/unique keys/);

    const onError = vi.fn();
    const host = document.createElement("div");
    document.body.append(host);
    const runtime = new SveltoLuaRuntime(host, { onError });
    runtimes.push(runtime);
    runtime.executeModule(`
      local M = {}
      function M.mount(svelto, parent, props)
        local scope = svelto.root_scope()
        local button = svelto.element("button")
        svelto.listen(button, "click", function() error("event boom") end)
        local roots = { button }
        svelto.append(parent, button)
        return svelto.component(scope, roots), roots
      end
      return M
    `);
    expect(() => host.querySelector("button")!.click()).not.toThrow();
    expect(onError).toHaveBeenCalledWith(expect.stringContaining("event boom"));
  });
});

function mount(source: string) {
  const host = document.createElement("div");
  document.body.append(host);
  const errors: string[] = [];
  const runtime = new SveltoLuaRuntime(host, { onError: (message) => errors.push(message) });
  runtimes.push(runtime);
  runtime.executeModule(source);
  const buttons = [...host.querySelectorAll<HTMLButtonElement>("button")];
  return {
    host,
    runtime,
    errors,
    button: buttons[0],
    batch: buttons[0],
    ignored: buttons[1],
    toggle: buttons[0],
    cycle: buttons[0],
  };
}
