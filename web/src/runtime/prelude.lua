local dom = {
  create_element = __svelto_dom_create_element,
  create_text = __svelto_dom_create_text,
  create_comment = __svelto_dom_create_comment,
  create_anchor = __svelto_dom_create_anchor,
  append = __svelto_dom_append,
  before = __svelto_dom_before,
  set_text = __svelto_dom_set_text,
  set_attr = __svelto_dom_set_attr,
  set_class = __svelto_dom_set_class,
  toggle_class = __svelto_dom_toggle_class,
  listen = __svelto_dom_listen,
  unlisten = __svelto_dom_unlisten,
  remove = __svelto_dom_remove,
  style = __svelto_dom_style,
  remove_style = __svelto_dom_remove_style,
}

function print(...)
  local values = table.pack(...)
  for index = 1, values.n do values[index] = tostring(values[index]) end
  __svelto_log(table.concat(values, "\t", 1, values.n))
end

local svelto = {}
local runtime = {
  root = nil,
  next_scope = 0,
  next_callback = 0,
  observer = nil,
  active_scope = nil,
  batch_depth = 0,
  flushing = false,
  queue = {},
}
local handlers = {}
local signal_methods = {}
local derived_methods = {}

local function raise(value)
  error(tostring(value), 0)
end

local function new_scope(parent)
  runtime.next_scope = runtime.next_scope + 1
  local scope = {
    id = runtime.next_scope,
    parent = parent,
    children = {},
    effects = {},
    signals = {},
    derived = {},
    listeners = {},
    disposers = {},
    nodes = {},
    styles = {},
    disposed = false,
    disposing = false,
  }
  if parent then parent.children[scope] = true end
  return scope
end

runtime.root = new_scope(nil)

local function owner_scope()
  return runtime.active_scope or runtime.root
end

local function require_scope(scope)
  if type(scope) ~= "table" or scope.disposed or scope.disposing then
    error("invalid or disposed svelto scope", 2)
  end
  return scope
end

local function with_scope(scope, fn, allow_disposing)
  if not allow_disposing then require_scope(scope) end
  local previous = runtime.active_scope
  runtime.active_scope = scope
  local ok, result = pcall(fn)
  runtime.active_scope = previous
  if not ok then raise(result) end
  return result
end

local function untrack(fn)
  local previous = runtime.observer
  runtime.observer = nil
  local ok, result = pcall(fn)
  runtime.observer = previous
  if not ok then raise(result) end
  return result
end

local function track(atom)
  local observer = runtime.observer
  if observer then
    observer.deps[atom] = true
    atom.subs[observer] = true
  end
end

local function clear_dependencies(observer)
  for atom in pairs(observer.deps) do atom.subs[observer] = nil end
  observer.deps = {}
end

local function queue_effect(effect)
  if effect.queued then return end
  effect.queued = true
  runtime.queue[#runtime.queue + 1] = effect
end

local function invalidate(atom, seen)
  seen = seen or {}
  if seen[atom] then return end
  seen[atom] = true
  for subscriber in pairs(atom.subs) do
    if subscriber.kind == "derived" then
      if subscriber.valid and not subscriber.dirty then
        subscriber.dirty = true
        invalidate(subscriber, seen)
      end
    elseif subscriber.active and not subscriber.dirty then
      subscriber.dirty = true
      queue_effect(subscriber)
    end
  end
end

local function dispose_effect(effect)
  if not effect.active then return end
  effect.active = false
  effect.dirty = false
  effect.queued = false
  clear_dependencies(effect)
  if effect.owner then effect.owner.effects[effect] = nil end
  local teardown = effect.teardown
  effect.teardown = nil
  if teardown then
    with_scope(effect.owner, teardown, true)
  end
end

local function run_effect(effect)
  if not effect.active then return end
  local previous_scope = runtime.active_scope
  runtime.active_scope = effect.owner
  if effect.teardown and not effect.persistent then
    local teardown = effect.teardown
    effect.teardown = nil
    teardown()
  end
  clear_dependencies(effect)
  local previous_observer = runtime.observer
  runtime.observer = effect
  local ok, result = pcall(effect.fn)
  runtime.observer = previous_observer
  runtime.active_scope = previous_scope
  if not ok then
    effect.dirty = false
    raise(result)
  end
  if result ~= nil and type(result) ~= "function" then
    error("svelto effects may only return a teardown function", 2)
  end
  effect.teardown = result
  effect.dirty = false
end

local function flush()
  if runtime.flushing or runtime.batch_depth > 0 then return end
  runtime.flushing = true
  local runs = 0
  local ok, err = pcall(function()
    while #runtime.queue > 0 do
      runs = runs + 1
      if runs > 10000 then error("svelto effect flush exceeded 10000 runs") end
      local effect = table.remove(runtime.queue, 1)
      effect.queued = false
      if effect.active and effect.dirty then run_effect(effect) end
    end
  end)
  runtime.flushing = false
  if not ok then
    for _, effect in ipairs(runtime.queue) do effect.queued = false end
    runtime.queue = {}
    raise(err)
  end
end

local function create_effect(fn, persistent)
  if type(fn) ~= "function" then error("svelto effect requires a function", 2) end
  local scope = owner_scope()
  local effect = {
    kind = "effect",
    fn = fn,
    owner = scope,
    deps = {},
    active = true,
    dirty = true,
    queued = false,
    persistent = persistent or false,
    teardown = nil,
  }
  scope.effects[effect] = true
  local ok, err = pcall(run_effect, effect)
  if not ok then
    dispose_effect(effect)
    raise(err)
  end
  return effect
end

local function dispose_scope(scope)
  if not scope or scope.disposed or scope.disposing then return end
  scope.disposing = true
  for child in pairs(scope.children) do dispose_scope(child) end
  scope.children = {}
  for effect in pairs(scope.effects) do dispose_effect(effect) end
  for _, dispose in pairs(scope.listeners) do dispose() end
  for _, dispose in pairs(scope.disposers) do dispose() end
  for derived in pairs(scope.derived) do
    derived.valid = false
    derived.dirty = true
    clear_dependencies(derived)
    derived.subs = {}
  end
  for signal in pairs(scope.signals) do
    signal.valid = false
    signal.subs = {}
  end
  for id in pairs(scope.styles) do dom.remove_style(id) end
  for node in pairs(scope.nodes) do dom.remove(node) end
  scope.listeners = {}
  scope.disposers = {}
  scope.styles = {}
  scope.nodes = {}
  scope.signals = {}
  scope.derived = {}
  scope.disposing = false
  scope.disposed = true
  if scope.parent then scope.parent.children[scope] = nil end
end

local function create_node(create)
  local scope = owner_scope()
  require_scope(scope)
  local node = create()
  scope.nodes[node] = true
  return node
end

local function roots(value)
  if type(value) ~= "table" then error("svelto render callbacks must return an array of nodes", 2) end
  local result = {}
  for index, node in ipairs(value) do
    if type(node) ~= "number" then error("svelto render roots must be numeric DOM handles", 2) end
    result[index] = node
  end
  return result
end

local function insert_roots(parent, anchor, nodes)
  for _, node in ipairs(nodes) do dom.before(parent, node, anchor) end
end

local function remove_roots(nodes)
  for _, node in ipairs(nodes) do dom.remove(node) end
end

local function cleanup_block(block)
  if not block then return end
  dispose_scope(block.scope)
  remove_roots(block.nodes)
end

local function render_in_scope(scope, fn, first, second, third)
  return untrack(function()
    return with_scope(scope, function() return fn(first, second, third) end)
  end)
end

local function move_roots(parent, anchor, nodes)
  insert_roots(parent, anchor, nodes)
end

local function signal_get(signal)
  if not signal.valid then error("attempt to read a disposed svelto signal", 2) end
  track(signal)
  return signal.value
end

function signal_methods:get()
  return signal_get(self)
end

function signal_methods:set(value)
  if not self.valid then return end
  self.value = value
  invalidate(self)
  flush()
end

function signal_methods:update(fn)
  if type(fn) ~= "function" then error("signal:update requires a function", 2) end
  if not self.valid then return end
  local value = untrack(function() return fn(self.value) end)
  self:set(value)
end

local function derived_get(derived)
  if not derived.valid then error("attempt to read a disposed svelto derived value", 2) end
  if derived.dirty then
    if derived.computing then error("cyclic svelto derived value", 2) end
    derived.computing = true
    clear_dependencies(derived)
    local previous = runtime.observer
    runtime.observer = derived
    local ok, value = pcall(derived.compute)
    runtime.observer = previous
    derived.computing = false
    if not ok then
      derived.dirty = true
      raise(value)
    end
    derived.value = value
    derived.dirty = false
  end
  track(derived)
  return derived.value
end

function derived_methods:get()
  return derived_get(self)
end

function svelto.root_scope()
  local parent = runtime.active_scope
  local scope = new_scope(parent or runtime.root)
  runtime.active_scope = scope
  return scope
end

function svelto.component(scope, component_roots)
  require_scope(scope)
  if runtime.active_scope == scope then runtime.active_scope = scope.parent end
  if component_roots == nil then component_roots = {} end
  if type(component_roots) ~= "table" then error("svelto.component roots must be an array", 2) end
  for index, node in ipairs(component_roots) do
    if type(node) ~= "number" then error("svelto component roots must be numeric DOM handles", 2) end
  end
  return {
    roots = function() return component_roots end,
    dispose = function() dispose_scope(scope) end,
  }
end

function svelto.state(value)
  local scope = owner_scope()
  require_scope(scope)
  local signal = setmetatable({
    kind = "signal",
    value = value,
    subs = {},
    valid = true,
  }, { __index = signal_methods })
  scope.signals[signal] = true
  return signal
end

function svelto.derived(fn)
  if type(fn) ~= "function" then error("svelto.derived requires a function", 2) end
  local scope = owner_scope()
  require_scope(scope)
  local derived = setmetatable({
    kind = "derived",
    compute = fn,
    value = nil,
    dirty = true,
    computing = false,
    deps = {},
    subs = {},
    valid = true,
  }, { __index = derived_methods })
  scope.derived[derived] = true
  return derived
end

function svelto.effect(fn)
  local effect = create_effect(fn, false)
  return { dispose = function() dispose_effect(effect) end }
end

function svelto.untrack(fn)
  return untrack(fn)
end

function svelto.batch(fn)
  runtime.batch_depth = runtime.batch_depth + 1
  local ok, result = pcall(fn)
  runtime.batch_depth = runtime.batch_depth - 1
  local flushed, flush_err = pcall(flush)
  if not ok then raise(result) end
  if not flushed then raise(flush_err) end
  return result
end

function svelto.flush()
  flush()
end

function svelto.on_dispose(fn)
  if type(fn) ~= "function" then error("svelto.on_dispose requires a function", 2) end
  local scope = owner_scope()
  require_scope(scope)
  scope.disposers[#scope.disposers + 1] = fn
end

function svelto.element(tag, attrs)
  local node = create_node(function() return dom.create_element(tostring(tag)) end)
  if attrs ~= nil then
    if type(attrs) ~= "table" then error("svelto.element attrs must be a table", 2) end
    for name, value in pairs(attrs) do svelto.attr(node, name, value) end
  end
  return node
end

function svelto.text(text)
  return create_node(function() return dom.create_text(svelto.to_text(text)) end)
end

function svelto.anchor()
  return create_node(function() return dom.create_anchor() end)
end

function svelto.comment(text)
  return create_node(function() return dom.create_comment(svelto.to_text(text)) end)
end

function svelto.append(parent, node)
  dom.append(parent, node)
end

function svelto.before(parent, node, anchor)
  dom.before(parent, node, anchor)
end

function svelto.set_text(node, text)
  dom.set_text(node, svelto.to_text(text))
end

function svelto.attr(node, name, value)
  local attribute_value = nil
  if value ~= nil then attribute_value = svelto.to_text(value) end
  dom.set_attr(node, tostring(name), attribute_value)
end

function svelto.truthy(value)
  return value ~= nil and value ~= false
end

function svelto.to_text(value)
  if value == nil or value == false then return "" end
  return tostring(value)
end

function svelto.default(value, fallback)
  if value == nil then return fallback end
  return value
end

function svelto.render_text(node, fn)
  return svelto.effect(function() svelto.set_text(node, fn()) end)
end

function svelto.render_attr(node, name, fn)
  return svelto.effect(function() svelto.attr(node, name, fn()) end)
end

function svelto.render_class_expr(node, base_class, fn)
  local base = base_class == nil and "" or svelto.to_text(base_class)
  return svelto.effect(function()
    dom.set_class(node, base, svelto.to_text(fn()))
  end)
end

function svelto.render_class_toggle(node, class_name, fn)
  local name = svelto.to_text(class_name)
  return svelto.effect(function()
    dom.toggle_class(node, name, svelto.truthy(fn()))
  end)
end

function svelto.listen(node, event, handler)
  if type(handler) ~= "function" then error("svelto.listen requires a Lua function", 2) end
  runtime.next_callback = runtime.next_callback + 1
  local id = runtime.next_callback
  handlers[id] = handler
  dom.listen(node, tostring(event), id)
  local scope = owner_scope()
  require_scope(scope)
  local disposed = false
  scope.listeners[id] = function()
    if disposed then return end
    disposed = true
    handlers[id] = nil
    dom.unlisten(node, tostring(event))
  end
end

function svelto.style(scope, id, css)
  require_scope(scope)
  local style_id = tostring(id)
  dom.style(style_id, tostring(css))
  scope.styles[style_id] = true
end

function svelto.render_if(parent, anchor, condition_fn, render_fn)
  local current = nil
  local region_owner = owner_scope()
  local effect
  effect = create_effect(function()
    local previous = current
    current = nil
    cleanup_block(previous)
    if svelto.truthy(condition_fn()) then
      local scope = new_scope(region_owner)
      local nodes = roots(render_in_scope(scope, render_fn, scope))
      insert_roots(parent, anchor, nodes)
      current = { scope = scope, nodes = nodes }
    end
  end, true)
  local cleanup = function()
    cleanup_block(current)
    current = nil
  end
  effect.teardown = cleanup
  return { dispose = function() dispose_effect(effect) end }
end

local function create_each_entry(region_owner, parent, anchor, item, index, render_fn)
  local scope = new_scope(region_owner)
  local item_signal = with_scope(scope, function() return svelto.state(item) end)
  local index_signal = with_scope(scope, function() return svelto.state(index) end)
  local nodes = roots(render_in_scope(scope, render_fn, item_signal, index_signal, scope))
  insert_roots(parent, anchor, nodes)
  return {
    scope = scope,
    item = item_signal,
    index = index_signal,
    nodes = nodes,
  }
end

local function update_each_entry(entry, item, index)
  if untrack(function() return entry.item:get() ~= item end) then entry.item:set(item) end
  if untrack(function() return entry.index:get() ~= index end) then entry.index:set(index) end
end

local function cleanup_each_entry(entry)
  cleanup_block({ scope = entry.scope, nodes = entry.nodes })
end

local function create_fallback(region_owner, parent, anchor, fallback_fn)
  local scope = new_scope(region_owner)
  local nodes = roots(render_in_scope(scope, fallback_fn, scope))
  insert_roots(parent, anchor, nodes)
  return { scope = scope, nodes = nodes }
end

local function each_items(items_fn)
  local items = items_fn()
  if type(items) ~= "table" then error("svelto each items must be an array", 2) end
  local result = {}
  for index, item in ipairs(items) do result[index] = item end
  return result
end

function svelto.render_each(parent, anchor, items_fn, render_fn, fallback_fn)
  local entries = {}
  local fallback = nil
  local region_owner = owner_scope()
  local effect
  effect = create_effect(function()
    local next_items = each_items(items_fn)
    if #next_items == 0 then
      for _, entry in ipairs(entries) do cleanup_each_entry(entry) end
      entries = {}
      if not fallback and fallback_fn then fallback = create_fallback(region_owner, parent, anchor, fallback_fn) end
      return
    end
    if fallback then cleanup_block(fallback); fallback = nil end
    local old_entries = entries
    entries = {}
    svelto.batch(function()
      for position, item in ipairs(next_items) do
        local index = position - 1
        local entry = old_entries[position]
        if entry then update_each_entry(entry, item, index) else entry = create_each_entry(region_owner, parent, anchor, item, index, render_fn) end
        entries[position] = entry
      end
    end)
    for index = #entries + 1, #old_entries do cleanup_each_entry(old_entries[index]) end
    for _, entry in ipairs(entries) do move_roots(parent, anchor, entry.nodes) end
  end, true)
  effect.teardown = function()
    for _, entry in ipairs(entries) do cleanup_each_entry(entry) end
    entries = {}
    cleanup_block(fallback)
    fallback = nil
  end
  return { dispose = function() dispose_effect(effect) end }
end

function svelto.render_keyed_each(parent, anchor, items_fn, key_fn, render_fn, fallback_fn)
  local entries = {}
  local fallback = nil
  local region_owner = owner_scope()
  local effect
  effect = create_effect(function()
    local next_items = each_items(items_fn)
    if #next_items == 0 then
      for _, entry in ipairs(entries) do cleanup_each_entry(entry) end
      entries = {}
      if not fallback and fallback_fn then fallback = create_fallback(region_owner, parent, anchor, fallback_fn) end
      return
    end
    if fallback then cleanup_block(fallback); fallback = nil end
    local keyed = {}
    local seen = {}
    for index, item in ipairs(next_items) do
      local key = untrack(function() return key_fn(item) end)
      if key == nil then error("svelto keyed each keys cannot be nil", 2) end
      if seen[key] then error("svelto render_keyed_each requires unique keys", 2) end
      seen[key] = true
      keyed[index] = { key = key, item = item }
    end
    local old_entries = entries
    local by_key = {}
    for _, entry in ipairs(old_entries) do by_key[entry.key] = entry end
    local used = {}
    entries = {}
    svelto.batch(function()
      for position, pair in ipairs(keyed) do
        local index = position - 1
        local entry = by_key[pair.key]
        if entry then
          used[entry] = true
          update_each_entry(entry, pair.item, index)
        else
          entry = create_each_entry(region_owner, parent, anchor, pair.item, index, render_fn)
          entry.key = pair.key
        end
        entries[position] = entry
      end
    end)
    for _, entry in ipairs(old_entries) do
      if not used[entry] then cleanup_each_entry(entry) end
    end
    for _, entry in ipairs(entries) do move_roots(parent, anchor, entry.nodes) end
  end, true)
  effect.teardown = function()
    for _, entry in ipairs(entries) do cleanup_each_entry(entry) end
    entries = {}
    cleanup_block(fallback)
    fallback = nil
  end
  return { dispose = function() dispose_effect(effect) end }
end

function __svelto_mount(module, parent)
  if type(module) ~= "table" or type(module.mount) ~= "function" then
    error("generated Lua module must return a table with mount(svelto, parent, props)", 2)
  end
  local ok, component, mount_roots = xpcall(function()
    return module.mount(svelto, parent, {})
  end, function(err)
    return tostring(err)
  end)
  if not ok then raise(component) end
  if type(component) ~= "table" or type(component.dispose) ~= "function" then
    error("generated mount must return a disposable svelto component", 2)
  end
  if type(component.roots) == "function" then
    local roots_ok, exposed_roots = pcall(component.roots, component)
    if not roots_ok then error(exposed_roots, 0) end
    roots(exposed_roots)
  elseif mount_roots ~= nil then
    roots(mount_roots)
  else
    error("generated component must expose roots()", 2)
  end
  if mount_roots ~= nil then roots(mount_roots) end
  __svelto_component = component
end

function __svelto_dispose_component()
  local component = __svelto_component
  __svelto_component = nil
  if component then component:dispose() end
end

function __svelto_inject_css(css)
  svelto.style(runtime.root, "__svelto_playground_css", css)
end

function __svelto_dispatch(callback_id, event_type, value, checked, key, target_id)
  local handler = handlers[callback_id]
  if not handler then return false end
  local event = {
    type = event_type,
    target = { id = target_id, value = value, checked = checked },
    key = key,
  }
  local ok, err = pcall(function()
    svelto.batch(function() handler(event) end)
  end)
  local flushed, flush_err = pcall(svelto.flush)
  if not ok then
    __svelto_report_error(tostring(err))
    return false
  end
  if not flushed then
    __svelto_report_error(tostring(flush_err))
    return false
  end
  return true
end
