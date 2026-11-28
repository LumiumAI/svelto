export interface SveltoEvent {
  type: string;
  target: { id: string; value: string | null; checked: boolean | null };
  key: string | null;
}

type Dispatch = (callbackId: number, event: SveltoEvent) => void;

export class DomBridge {
  private nextId = 1;
  private readonly nodes = new Map<number, Node>();
  private readonly listeners = new Map<
    string,
    { callbackId: number; listener: EventListener }
  >();
  private readonly classes = new Map<
    number,
    { base: string; expression: string; toggles: Map<string, boolean> }
  >();
  private readonly styles = new Map<string, HTMLStyleElement>();
  private readonly hostId: number;

  constructor(
    host: Node,
    private readonly dispatch: Dispatch,
  ) {
    this.hostId = this.nextId++;
    this.nodes.set(this.hostId, host);
  }

  get host(): number {
    return this.hostId;
  }

  node(id: number): Node {
    const node = this.nodes.get(id);
    if (!node) throw new Error(`Unknown svelto DOM node ${id}`);
    return node;
  }

  element(id: number): HTMLElement {
    const node = this.node(id);
    if (!(node instanceof HTMLElement)) {
      throw new Error(`svelto DOM node ${id} is not an element`);
    }
    return node;
  }

  createElement(tag: string): number {
    return this.add(document.createElement(tag));
  }

  createText(text: string): number {
    return this.add(document.createTextNode(text));
  }

  createComment(text = ""): number {
    return this.add(document.createComment(text));
  }

  createAnchor(): number {
    return this.createComment();
  }

  private add(node: Node): number {
    const id = this.nextId++;
    this.nodes.set(id, node);
    return id;
  }

  append(parent: number, child: number): void {
    this.node(parent).appendChild(this.node(child));
  }

  before(parent: number, child: number, anchor: number): void {
    this.node(parent).insertBefore(this.node(child), this.node(anchor));
  }

  setText(id: number, text: string): void {
    const node = this.node(id);
    if (node.nodeType !== Node.TEXT_NODE && node.nodeType !== Node.COMMENT_NODE) {
      throw new Error(`svelto DOM node ${id} cannot hold text`);
    }
    node.nodeValue = text;
  }

  setAttr(id: number, name: string, value: string | null): void {
    const node = this.element(id);
    if (value === null) node.removeAttribute(name);
    else node.setAttribute(name, value);
  }

  setClass(id: number, base: string | null, expression: string | null): void {
    const state = this.classes.get(id) ?? {
      base: "",
      expression: "",
      toggles: new Map<string, boolean>(),
    };
    state.base = base ?? "";
    state.expression = expression ?? "";
    this.classes.set(id, state);
    this.refreshClass(id, state);
  }

  toggleClass(id: number, name: string, active: boolean): void {
    const state = this.classes.get(id);
    if (!state) {
      this.element(id).classList.toggle(name, active);
      return;
    }
    state.toggles.set(name, active);
    this.refreshClass(id, state);
  }

  private refreshClass(
    id: number,
    state: { base: string; expression: string; toggles: Map<string, boolean> },
  ): void {
    const toggles = [...state.toggles].filter(([, active]) => active).map(([name]) => name);
    const className = [state.base, state.expression, ...toggles].filter(Boolean).join(" ");
    this.element(id).setAttribute("class", className);
  }

  listen(id: number, event: string, callbackId: number): void {
    const node = this.element(id);
    const key = `${id}:${event}`;
    this.unlisten(id, event);
    const listener: EventListener = (event) => {
      this.dispatch(callbackId, {
        type: event.type,
        target: eventTarget(node),
        key: event instanceof KeyboardEvent ? event.key : null,
      });
    };
    node.addEventListener(event, listener);
    this.listeners.set(key, { callbackId, listener });
  }

  unlisten(id: number, event: string): void {
    const key = `${id}:${event}`;
    const registered = this.listeners.get(key);
    if (!registered) return;
    this.element(id).removeEventListener(event, registered.listener);
    this.listeners.delete(key);
  }

  remove(id: number): void {
    if (!this.nodes.has(id)) return;
    const node = this.node(id);
    for (const key of [...this.listeners.keys()]) {
      if (key.startsWith(`${id}:`)) {
        this.unlisten(id, key.slice(key.indexOf(":") + 1));
      }
    }
    node.parentNode?.removeChild(node);
    this.nodes.delete(id);
    this.classes.delete(id);
  }

  injectStyle(id: string, css: string): void {
    this.styles.get(id)?.remove();
    const style = document.createElement("style");
    style.dataset.sveltoStyle = id;
    style.textContent = css;
    document.head.appendChild(style);
    this.styles.set(id, style);
  }

  removeStyle(id: string): void {
    this.styles.get(id)?.remove();
    this.styles.delete(id);
  }

  dispose(): void {
    for (const id of [...this.nodes.keys()]) {
      if (id !== this.hostId) this.remove(id);
    }
    for (const id of this.styles.keys()) this.removeStyle(id);
    this.listeners.clear();
  }
}

function eventTarget(node: Node): SveltoEvent["target"] {
  if (node instanceof HTMLInputElement) {
    return {
      id: node.id,
      value: node.type === "checkbox" || node.type === "radio" ? null : node.value,
      checked: node.type === "checkbox" || node.type === "radio" ? node.checked : null,
    };
  }
  if (node instanceof HTMLSelectElement) {
    return { id: node.id, value: node.value, checked: null };
  }
  if (node instanceof HTMLTextAreaElement) {
    return { id: node.id, value: node.value, checked: null };
  }
  return {
    id: node instanceof Element ? node.id : "",
    value: node instanceof HTMLElement ? node.textContent : null,
    checked: null,
  };
}

