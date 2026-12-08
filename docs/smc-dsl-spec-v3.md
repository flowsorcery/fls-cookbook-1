# SMC DSL Specification v3

> **[Canonical copy — statig-pico2w]** Resolved 2026-11-10 from the scattered v3
> copies: the frozen base (`edgelinkd/3rd-party/smc/dsl-spec-v3.md`, 606 lines) and
> two identical living copies (`edgelinkd/crates/hsmc/docs/`, `emb-book/`, 819 lines)
> that added µs time units, exact-decimal parsing, `.rn` expression fragments, and
> the `bind` block. **This copy** = base + µs units + the `bind` block — everything
> the `tools/smc-statig` compiler in this repo implements and the 19-file `smc/`
> corpus exercises. **Deliberately excluded** (edgelink-only): `.rn` rune expression
> fragments and their hook/precedence rules, and edgelink's exact-decimal-duration
> amendment (decimals *lex* here but are untested in this compiler — author integer
> microseconds). Compatibility contract: any change to `tools/smc-statig` that
> alters this language surface bumps the spec version (v3 → v4), never silently.
> Corpus comments occasionally reference the edgelink toolchain (`qspy`, trace
> ring) the corpus files originated with; treat those as provenance, not features
> of this project. The `bind`-vs-fragment relationship and the two-compiler
> landscape are documented in `docs/bind-vs-expression-fragments.md`.

Target specification. Builds on v2 (as-implemented) with bug fixes, UML statechart
completeness additions, and test corpus compliance corrections.

## Changes from v2

### Bug Fixes

1. **`]name` token** — Fix lexer to produce `rbracket_close` when `]` appears at the start of a state declaration (not as an attribute bracket closer). Or unify to use `rbracket` consistently.

2. **Dotted identifiers** — Add `.` to `isIdentContinue` in the lexer so `Active.Running` remains a single token. Transition `from`/`to` fields consume the full dotted identifier.

3. **Right-to-left arrows** — Parser must swap `from`/`to` for `<-`, `<=`, `<<`, `<:`, `<<=`. The original arrow lexeme is preserved for display but the source/target are semantically reversed.

4. **Nesting depth** — Unify to a single limit. Recommend 16 (matches semantic analyzer).

5. **Internal transitions preserved** — Transitions inside composite states and parallel regions must be collected, not discarded. Store in `ASTState.transitions` and propagate through the model.

6. **`:=` vs `:>`** — Change lexer from `:=` to `:>` to match v1 spec. `:=` was never documented.

### New Features

7. **Delayed transitions** — `after <duration>` event syntax
8. **Automatic/eventless transitions** — Unguarded transitions that fire on entry
9. **Raised events** — `^event_name` in transition actions
10. **Deferred events** — `defer event_name` in state declarations
11. **History state deep/shallow** — Explicit `H` vs `H*` semantics

---

## Comments

Three forms. `//` and `#` line comments attach to the next AST element.
`/* */` block comments are stripped and not attached.

**v3 change:** `#` comments now survive the lexer and attach to the following element
(parity with `//`). Previously `#` was consumed by the lexer before token emission.

```
// line comment — attached to following state or transition
# line comment — attached to following state or transaction
/* block comment — stripped, not attached */
```

## State Declarations

### Implicit Declaration

```smc
on => off;
```

### Explicit Declaration

```smc
state_name;
state_name [attr="value"];
state_name: entry/ action exit/ action;
```

Comma-separated with optional semicolon:

```smc
initial, idle, running, final;
```

### Pseudo-State Keywords

```smc
initial start;        // initial pseudo-state named "start"
final end;            // final pseudo-state named "end"
choice decide;        // choice pseudo-state (diamond)
fork split;           // fork bar
join merge;           // join bar
junction route;       // junction (static conditional)
history mem;          // shallow history (remembers sibling)
deephistory deepmem;  // deep history (remembers nested config)
terminate abort;      // terminate pseudo-state
```

Bare keywords (no name) use the keyword as the name:

```smc
initial;
final;
```

### Symbol Prefixes

| Prefix | Type | Example |
|--------|------|---------|
| `^` | choice | `^fraud?` |
| `]` | fork/join | `]sync` |

`^name` creates a choice pseudo-state. `]name` creates a fork pseudo-state. The type
can be overridden with `[type=join]`.

### Parallel State Suffix

```smc
system.parallel { ... };
```

### State Attributes

```smc
state_name [attr1="value" attr2="value" boolean_attr];
```

| Attribute | Value Type | Description |
|-----------|-----------|-------------|
| `label` | quoted string | Display name |
| `color` | quoted string | Color (hex or named) |
| `active` | boolean (no value) | Mark as active |
| `class` | quoted string | CSS class for SVG |
| `type` | quoted string | Override state type |
| `width` | number | Width |
| `id` | quoted string | Explicit numeric or string ID for bytecode |

### Activities

```smc
running:
  entry/ start_motor
  do/ maintain_speed
  exit/ stop_motor
;
```

Activity kinds: `entry/`, `exit/`, `do/`. The `/` is optional.

### Deferred Events

New in v3. A state can declare events to defer while active:

```smc
busy:
  defer log_event
  defer status_check
;
```

Deferred events are queued and not processed until the state machine transitions
to a state that does not defer them.

## Composite States (Nested)

```smc
"tape player" {
  stopped, playing, paused;
  stopped => playing: play;
  playing => stopped: stop;
};
```

**v3 change:** Transitions inside composite states are now preserved in the model and
propagated to bytecode compilation.

Activities on composite states:

```smc
"tape player":
  entry/ power_on
  exit/ power_off
{
  stopped, playing, paused;
  stopped => playing: play;
};
```

### Default Initial State

A composite state may declare an `initial` child:

```smc
active {
  initial start;
  running;
  paused;
  initial => running;
};
```

If no `initial` child exists, the first child state is the default entry point.

## Parallel States (Regions)

```smc
system.parallel {
  region1 {
    A, B;
    A => B: go;
  },
  region2 {
    C, D;
    C => D: go;
  }
};
```

**v3 change:** Transitions inside regions are preserved.

## Transitions

### Basic Syntax

```
from => to;
from => to: label;
from => to [attrs]: label;
```

### Arrow Operators

**Left-to-right (source on left, target on right):**

| Operator | Notes |
|----------|-------|
| `->` | Default. Infers `type=internal` in core parser |
| `=>` | Default. Infers `type=external` |
| `>>` | Display variant |
| `--` | Display variant |
| `==` | Display variant |
| `=>>` | Display variant |
| `:>` | Display variant (was `:=` in v2) |

**Right-to-left (source on right, target on left):**

| Operator | Notes |
|----------|-------|
| `<-` | Parser swaps from/to |
| `<=` | Parser swaps from/to |
| `<<` | Parser swaps from/to |
| `<:` | Parser swaps from/to |
| `<<=` | Parser swaps from/to |

**v3 change:** Right-to-left arrows semantically reverse `from`/`to`. The original
lexeme is preserved for display and round-tripping.

### Transition Type

| Type | Arrow Default | Semantics |
|------|--------------|-----------|
| `external` | `=>` | Source state exits, target state enters |
| `internal` | `->` | Source state does NOT exit/re-enter |

Explicit override via attribute:

```smc
playing => playing [type=internal]: ingest drink;
```

### Transition Label

After the colon, decomposed into event, guard, and action:

```smc
from => to: event_name [guard_condition] / action_body;
```

Components:

```
label     ::= event_part? guard_part? action_part?
guard_part ::= "[" guard_expr "]"
action_part ::= "/" action_body
event_part  ::= (token)+ until "[" | "/" | ";" | "}" | EOF
guard_expr  ::= (token)+ inside brackets
action_body ::= (token)+ until ";" | "}" | EOF
```

Multiple guards are not supported. Use `&&` or `||` inside a single guard expression.

If only an event is present (no guard, no action), it is stored in `.label`.

### Delayed Transitions

New in v3. Use `after <duration>` as the event:

```smc
green => yellow: after 3s;
busy => timeout: after 500ms;
pulse => done: after 200us;
waiting => expired: after 10;
```

Duration formats:
- `<number>s` — seconds
- `<number>ms` — milliseconds
- `<number>us` — microseconds
- `<number>` — milliseconds (default unit)

A delayed transition fires automatically if the machine remains in the source state
for the specified duration without transitioning away.

**Time units in this project (µs canonical):** the `us` suffix joins `s` and `ms`,
and this compiler carries all delays canonically in **microseconds**
(`delay_us: u64` in the model; generated embassy code arms
`Timer::after(Duration::from_micros(us))`). Bare-number durations (`after 10;`)
parse per the default unit (ms); the unit suffix is consumed only when present.
Decimal durations (`1.5ms`) **lex** as a single number token but are not
exercised by the corpus and untested in this compiler — author integer
microseconds. Unknown unit suffixes (e.g. `after 5 parsecs`) are not delays: the
event interns as a plain event name. (edgelink's stricter exact-representation
and overflow-refusal rules live in its living copy; not adopted here.)

### Automatic (Eventless) Transitions

A transition with no event and no guard fires immediately upon entering the source
state:

```smc
checking => approved: [all_clear];
checking => rejected;
```

`checking => rejected;` has no event, no guard, no action. It fires unconditionally
on entry. The semantic analyzer should warn if multiple unconditional eventless
transitions exist from the same state.

### Raised Events in Actions

New in v3. Transition actions can raise (generate) events:

```smc
done => final: / complete ^cleanup;
idle => busy: start / ^engine_on;
```

The `^event_name` syntax within an action body generates an internal event. The event
is queued and processed after the current transition completes.

Syntax within action body:

```
action_body ::= (action_token)+
action_token ::= "^" IDENTIFIER | literal_token
```

Multiple raised events:

```smc
done => final: / ^cleanup ^log_complete;
```

### Self Transitions

A transition from a state to itself:

```smc
counting => counting: tick / increment;
```

Self transitions cause exit and re-entry of the state. Use `[type=internal]` to
skip exit/re-entry.

### Transition Attributes

```smc
from => to [color="red" width=3]: label;
```

| Attribute | Value Type | Description |
|-----------|-----------|-------------|
| `color` | quoted string | Line color |
| `width` | number | Line width |
| `class` | quoted string | CSS class |
| `type` | quoted string | `internal` or `external` |

## History State Semantics

### Shallow History

```smc
history mem;
```

When the state machine re-enters the containing composite state via the history
pseudo-state, it resumes at the most recently active **direct child** state. Nested
states are not remembered.

### Deep History

```smc
deephistory mem;
```

When the state machine re-enters the containing composite state via the deep history
pseudo-state, it resumes the entire nested state configuration, including states
inside nested composite states.

### Default History

If the composite state has never been entered (no history to restore), the transition
from the history pseudo-state goes to a default state:

```smc
active {
  initial start;
  history H;
  running;
  paused;

  H => running;      // default if no history
  initial => running;
};

// When resuming:
paused => H: resume;
// If active was in "paused", goes to "paused"
// If never entered, goes to "running" (default)
```

## Identifier Rules

### Bare Identifiers

Start: `[a-zA-Z_]`, `?`, `*`
Continue: `[a-zA-Z0-9_]`, `-`, `.`, `?`, `*`

**v3 change:** `.` is now an identifier continuation character. `Active.Running`
is a single token.

Examples: `on`, `on-off`, `Active.Running`, `fraud?`, `first.thing`

### Quoted Identifiers

Double-quoted strings for names containing spaces or special characters:

```smc
"on backlog" => doing: start;
```

No escape sequences inside quotes.

### Keywords

Reserved (case-sensitive):

`initial`, `final`, `choice`, `fork`, `join`, `junction`, `history`, `deephistory`,
`terminate`, `parallel`, `entry`, `exit`, `do`, `after`, `defer`

`Initial`, `FINAL`, etc. are regular identifiers.

### Numbers

Integer or decimal: `42`, `3.5`, `500ms` (unit suffix stripped after parsing).

## State Types Reference

| Type | Declaration | UML Notation |
|------|------------|--------------|
| `regular` | Default (no keyword) | Rounded rectangle |
| `initial` | `initial` keyword | Filled circle |
| `final` | `final` keyword | Bullseye (circle within circle) |
| `choice` | `choice` keyword or `^` prefix | Diamond |
| `fork` | `fork` keyword or `]` prefix | Horizontal bar |
| `join` | `join` keyword or `]name [type=join]` | Horizontal bar |
| `junction` | `junction` keyword | Filled circle (static) |
| `history` | `history` keyword | H in circle |
| `deephistory` | `deephistory` keyword | H* in circle |
| `terminate` | `terminate` keyword | X |
| `parallel` | `.parallel` suffix | Dashed rectangle with regions |

### Condition States (Choice vs Junction)

- **Choice** — Dynamic runtime decision. Guards are evaluated at runtime. Must have
  one outgoing transition whose guard is true. If no guard matches, behavior is
  undefined (semantic analyzer should warn).

- **Junction** — Static decision. Guards are evaluated once and the path is fixed.
  Semantically equivalent to a chain of guards resolved at compile time.

## Semantic Validation

1. **Duplicate states** — Error if same name at same scope
2. **Initial state required** — Error if no `initial` pseudo-state
3. **Single initial state** — Error if multiple `initial` pseudo-states at same scope
4. **Transition targets valid** — Error if target not declared (except `initial`)
5. **Parent references** — Error if parent missing or circular
6. **Nesting depth** — Error if > 16 levels (unified limit)
7. **Reachability** — Warning for unreachable states
8. **Implicit states** — Warning for undeclared states in transitions
9. **Condition state coverage** — Warning if a choice/junction has no `else` or default path
10. **Deferred event conflicts** — Warning if deferred events conflict with transition events

## Formal Grammar

```
program         ::= element* EOF

element         ::= comment
                |  transition
                |  state_list

comment         ::= "//" (token)* NEWLINE
                |  "#" (token)* NEWLINE

state_list      ::= state_decl ("," state_decl)* ";"?

state_decl      ::= state_prefix? name? (".parallel")?
                    attributes?
                    (":" state_body)?

state_prefix    ::= state_keyword | "^" | "]"

state_keyword   ::= "initial" | "final" | "choice" | "fork" | "join"
                |  "junction" | "history" | "deephistory" | "terminate"

name            ::= IDENTIFIER | STRING_LITERAL

state_body      ::= activities? ("{" parallel_body | composite_body)?
                |  activities

activities      ::= (activity | defer_decl)+
activity        ::= ("entry" | "exit" | "do") "/"? body
defer_decl      ::= "defer" event_name
body            ::= (token)+ until next activity | defer | ";" | "{" | EOF
event_name      ::= IDENTIFIER

parallel_body   ::= region ("," region)* "}" ";"?

region          ::= IDENTIFIER "{" element* "}"

composite_body  ::= element* "}" ";"?

attributes      ::= "[" (attr ("," attr)*)? "]"
attr            ::= IDENTIFIER ("=" value)?
value           ::= (token)+ until "]" | "," | IDENTIFIER

transition      ::= source arrow target attributes? (":" label)? ";"?

source          ::= qualified_name
target          ::= qualified_name
qualified_name  ::= IDENTIFIER ("." IDENTIFIER)*
                |  STRING_LITERAL
                |  state_prefix IDENTIFIER?

arrow           ::= LTR_ARROW | RTL_ARROW
LTR_ARROW       ::= "=>" | "->" | ">>" | "--" | "==" | "=>>" | ":>"
RTL_ARROW       ::= "<-" | "<=" | "<<" | "<:" | "<<="

label           ::= event_part? guard_part? action_part?
event_part      ::= "after" duration
                |  (token)+ until "[" | "/" | ";" | "}" | EOF
guard_part      ::= "[" guard_expr "]"
guard_expr      ::= (token)+
action_part     ::= "/" action_body
action_body     ::= (action_token)+
action_token    ::= "^" IDENTIFIER    // raised event
                |  literal_token

duration        ::= NUMBER ("s" | "ms" | "us")?

IDENTIFIER      ::= [a-zA-Z_?*][a-zA-Z0-9_.\-\?*]*
STRING_LITERAL  ::= '"' (any char except '"')* '"'
NUMBER          ::= [0-9]+ ("." [0-9]+)?
```

## Migration from v2 to v3

| Change | Action Required |
|--------|----------------|
| `:=` arrow | Replace with `:>` |
| Unquoted dotted names | Remove quotes: `"Active.Running"` → `Active.Running` |
| Right-to-left arrows | Verify `from`/`to` are semantically correct (they may reverse) |
| `[guard]` without `:` | Add colon: `to [guard]` → `to: [guard]` |
| `/action` without `:` | Add colon: `to /action` → `to: /action` |
| `forkjoin` type | Replace with separate `fork` and `join` |
| `history.deep` | Replace with `deephistory` keyword |

## Test Corpus Compliance Notes

The following corpus files need updates to comply with v3:

### tests/corpus/03-nested/nested.smc

Dotted identifiers `Active.Running`, `Active.Paused` in transitions. **v3 makes these
valid** (dots are now part of identifiers). No file change needed.

### tests/corpus/05-guards/guards.smc

Guards without colon are parsed as attributes. Fix:

```smc
# Before (broken):
Idle => Running [is_ready];
# After (correct):
Idle => Running: [is_ready];
```

### tests/corpus/06-actions/actions.smc

Actions without colon leak tokens. Fix:

```smc
# Before (broken):
Idle => Active /engage;
# After (correct):
Idle => Active: /engage;
```

### tests/corpus/07-choice/choice.smc

Same guard issue as 05-guards. Fix:

```smc
# Before (broken):
check => State2 [condition_a];
# After (correct):
check => State2: [condition_a];
```

### tests/corpus/04-parallel/parallel.smc and 08-history/history.smc

Internal transitions are preserved in v3. No file change needed, but the implementation
must be fixed to store them.

---

## The `bind` block — vocabulary action/guard bindings

> **[Spec D, 2026-11-09]:** The DSL grows a trailing `bind` block: native
> authoring of name → vocabulary-op bindings, the intended main road to
> hardware. Guards attach via the EXISTING bracket position — only the bind
> block is new syntax; state/transition actions and guards keep their
> existing name grammar, and a bound name simply resolves to its op.

```smc
// motor.smc — vocabulary-only: drives a pin, reacts to a sensor
initial;
Idle; Running;
initial => Idle;
Idle     : entry/ motor_off;
Running  : entry/ motor_on;
Idle     => Running : start;
Running  => Idle    : stop;
Running  => Idle    : fault [overtemp];

bind motor_on  = pin_set m1 high;
bind motor_off = pin_set m1 low;
bind overtemp  = cmp t1 > 512;
```

### Grammar

`bind` statements are top-level elements, typically written after the
transition list (the "trailing bind block"; the parser accepts them
anywhere at top level). `bind` is a CONTEXTUAL keyword — recognized by the
shape `bind <name> =`, so a state named `bind` keeps parsing as a state.

```
bind_stmt   ::= "bind" IDENTIFIER "=" bind_target ";"
bind_target ::= "pin_set" IDENTIFIER ("high" | "low")
              | "pin_toggle" IDENTIFIER
              | "pwm_duty" IDENTIFIER NUMBER          ; integer 0..=100
              | "cmp" IDENTIFIER cmp_op NUMBER        ; integer (i32 range)
cmp_op      ::= "==" | "!=" | ">" | "<" | ">=" | "<="
```

- `<name>` binds an action or guard NAME (the same identifier space the
  label grammar uses); one bind per name.
- `<slot>` is an OPAQUE identifier — board-resolved at apply; the compiler
  never validates slot names against any board (the io-slot law, reused).
- `cmp` is the guard form: the comparison model is deliberately small
  (one comparison per guard; no `and`/`or` compounds — later).

### Compile-time refusals (all loud, all named)

| Refusal                          | Example                             |
|----------------------------------|-------------------------------------|
| unknown op kind                  | `bind x = warp m1;`                 |
| malformed args — bad level      | `bind x = pin_set m1 medium;`       |
| malformed args — duty range     | `bind x = pwm_duty m1 150;`         |
| malformed args — non-integer    | `bind x = pwm_duty m1 50.5;`, `cmp t1 > 5.5` |
| unknown comparison op           | `bind x = cmp t1 => 5;`             |
| name bound twice in the block   | two `bind x = ...;`                 |

A referenced name with NO binding in the block is not a compile error in
this compiler: the name passes through to the generated module as a plain
action/guard name (collected into its action-name metadata). There is no
board-side resolution arm here.

### This project's compilation of binds

`tools/smc-statig` compiles the bind block directly into the generated
Rust module — no wire format, no mount gate. Bound names resolve to
op/slot tables emitted into the module (`BindTarget::{PinSet, PinToggle,
PwmDuty, Cmp …}` in `model.rs`; slot collection in `codegen.rs`); guard
comparisons bind inline (`cmp t1 > 512` compiles to a slot comparison).
Capabilities are not declared — there is no `# caps:` line in this
project.

