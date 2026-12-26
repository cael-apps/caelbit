// Example CaelBit extension, written in Rhai (https://rhai.rs/book/).
// It adds a status line, a few buttons, a list to pick from and a hotkey for a made-up game
// called "Game.exe". Copy it and change the pattern and offsets for your game.
//
// What an extension can do: read and change the attached program's memory, search for byte
// patterns, follow pointers, add controls to the Extensions tab, bind hotkeys and write to the log.
// What it can't do: open files, use the internet, or run other programs.

// ---- The top level runs once, when you turn the extension on. Create the controls here.
ui_label("Status", "status_text");          // a line of text, refreshed twice a second

// A section is a block with a title in the Extensions tab. The controls added after ui_section
// go in that block, until the next ui_section. An extension doesn't have to use sections.
ui_section("Gold");
ui_button("Give 1,000 gold", "give_gold");  // a button that calls give_gold()
ui_number("Set gold to", "set_gold");       // a text box with a "Set" button

ui_section("Health");
ui_toggle("Lock health", "lock_health");
// A picker is a button that shows the current choice and opens a list to search and choose from.
// Here it reads on from the switch before it: "Lock health  at [100]".
//   "health_rows"  gives the rows, every time the list is opened
//   "pick_health"  is called with the key of the row that was picked
//   "health_text"  says what the button shows. It can be left out: the button then shows the
//                  row picked last, and "Choose…" until something is picked.
ui_picker("at", "health_rows", "pick_health", "health_text");

bind_key("Ctrl+Shift+G", "give_gold");      // works while the game is in front

fn game() { "Game.exe" }

// State lives in `this`, an object map that keeps its contents while the extension is on.
// Helper functions that use `this` must be called as `this.helper()` so they get `this` too.

// Called when CaelBit attaches to a program (and right away if it already is).
fn on_attach() {
    this.player = 0;
    // Find the code that loads the player pointer:  mov rax,[rip+????????]
    let hit = find_pattern(game(), "48 8B 05 ?? ?? ?? ?? 48 85 C0 74 ?? 8B 48 18");
    if hit == 0 {
        warn("Couldn't find the player. Is this the right game, and the right game version?");
        return;
    }
    // The 4 bytes after "48 8B 05" are a distance measured from the end of that 7-byte instruction.
    let ptr = rip_target(hit, 3, 7);
    register_symbol("PlayerPtr", ptr);       // tables can now use addresses like [PlayerPtr]+80
    this.player = ptr;
    log(`Player pointer found at ${hex(ptr)}`);
}

fn on_detach() {
    this.player = 0;
}

fn found() { is_attached() && (this.player ?? 0) != 0 }    // `??` gives 0 if not set yet
fn gold_addr() { follow(this.player, [0x18]) }          // [PlayerPtr]+18
fn health_addr() { follow(this.player, [0x40, 0x1C]) }  // [[PlayerPtr]+40]+1C

fn status_text() {
    if !is_attached() { return "not attached"; }
    if !this.found() { return "player not found"; }
    `gold ${read_u32(this.gold_addr())}, health ${read_f32(this.health_addr())}`
}

fn give_gold() {
    if !this.found() { return; }
    let a = this.gold_addr();
    write_u32(a, read_u32(a) + 1000);
    log("Gave 1,000 gold");
}

fn set_gold(text) {
    if !this.found() { return; }
    write_u32(this.gold_addr(), parse_int(text));
}

fn lock_health(on) {
    this.lock = on;
}

// The rows of the picker's list. CaelBit calls this every time the list is opened, so the list
// can say what is true at that moment. A row is one of:
//   "100"                  a text, which is shown and is also what pick_health() is called with
//   ["100", 100]           a text to show, and a key: what pick_health() is called with instead
//   ["100", 100, "full"]   the same, with a note that is shown dimmer beside the text
// A key is a number or a text. Typing in the list's search box looks through texts and notes.
// A long list (thousands of rows is fine) is best made in one go with map(), as in
//   items.map(|it| [it.name, it.address, it.kind])
fn health_rows() {
    let rows = [["50", 50, "half"], ["100", 100, "full"], ["200", 200, "double"]];
    if this.found() {
        let now = read_f32(this.health_addr()).to_int();
        rows.push([`${now}`, now, "what it is now"]);
    }
    rows
}

// Called with the key of the row that was picked.
fn pick_health(amount) {
    this.hold = amount;
    log(`Health will be held at ${amount}`);
}

// What the picker's button shows: 100 until something else is picked. CaelBit calls this when the
// extension is turned on, after a control of the extension was used, and as often as a ui_label's
// function while a program is attached. It also runs with no program attached, so it mustn't
// read memory without looking at is_attached() first. "" shows "Choose…".
fn health_text() { `${this.hold ?? 100}` }

// Runs every 100 ms while the extension is on and a program is attached.
fn on_tick() {
    if this.lock == true && this.found() {
        write_f32(this.health_addr(), this.hold ?? 100);
    }
}
