# plucky

[![CI](https://github.com/sambrightman/plucky/actions/workflows/ci.yml/badge.svg)](https://github.com/sambrightman/plucky/actions/workflows/ci.yml)

<img src="assets/logo.png" alt="A plucky chick in a red scarf, braving the breeze" width="200" align="right">

Pick strings out of what the terminal has already shown, from the keyboard,
and put them on the command line.

Press a key at the shell prompt. The screen stays as it was, dimmed, with
everything a matcher recognises underlined: file names, URLs, the files
`git status` listed, and so on. Move between them, select some, press Enter,
and they are inserted where the cursor was.

```
ready$ git status
On branch master
Changes not staged for commit:
  (use "git add <file>..." to update what will be committed)
        modified:   .bash_yank_any
        modified:   docs/yank-any.md
        modified:   tests/yank_any_test.py

no changes added to commit

 2/4 git-status │ depth 1/5 │ 1 selected   p/n move  TAB select  ? keys  q cancel
```

The status and the main keys share the last row of the screen, so nothing
moves when the picker opens; a wider window shows more keys. `?` lists all of
them under it.

It works in any terminal, because it does not ask the terminal for anything:
it keeps the output itself.

## The parts

| Command | What it is |
|---|---|
| `plucky watch` | Runs your shell on a pseudo-terminal, passes every byte through, and keeps a model of the screen and scrollback |
| `plucky init bash` | Prints the shell integration: marks around each command, and the key binding |
| `plucky pick` | The picker. Asks the watcher for a snapshot, draws it, prints what you chose |
| `plucky matches` | Lists what the picker would offer, for trying matchers out |
| `plucky dump` | Prints the history, with each command's line, directory and exit status |
| `plucky config` | Prints the built-in configuration, which documents every setting |

## Setting up

Install with cargo, which puts `plucky` in `~/.cargo/bin`:

```
cargo install plucky
```

or build a checkout with `cargo build --release`; the binary is then
`target/release/plucky`.

To try it in one terminal without changing anything:

```
target/release/plucky watch --login
eval "$(/path/to/plucky init bash)"
```

To have it always, put this at the very top of `~/.bash_profile`:

```bash
if [[ -z ${PLUCKY_SOCK-}${PLUCKY_OFF-} && $- == *i* && -t 0 && -t 1 ]] && command -v plucky >/dev/null; then
    exec plucky watch -- "$BASH" -l
fi
```

(`plucky watch --login` with no command runs `$SHELL` as a login shell
instead. Naming the shell matters when the one you use is not the one in the
password file: a bash started under the name `-bash`, which is what `--login`
does, sets `BASH` and so often `SHELL` to the password file's shell.)

and this at the end, after `PS1` and `PROMPT_COMMAND` are set:

```bash
eval "$(plucky init bash)"
```

The first makes the terminal's shell replace itself with the watcher, which
starts the shell again inside it. `PLUCKY_SOCK` is set inside the watcher and
`PLUCKY_OFF` if the watcher could not start, so it happens once. If `plucky`
is missing or cannot watch, you get an ordinary shell.

Needs bash 4.4 or later. The key is `M-;` (Escape then `;`); set
`PLUCKY_KEY`, in the form `bind` takes (`'\C-x\C-p'`), before the `eval` to
change it.

## Keys

| Single key | emacs (default) | vi | Action |
|---|---|---|---|
| `p` `n` | `C-p` `C-n`, arrows | `k` `j`, arrows | Previous and next match |
| `<` `>` | `M-<` `M->` | `g` `G` | First and last match |
| `b` `f` | `M-v` `C-v` | `C-b` `C-f` | Page up and down |
| `[` `]` | `M-p` `M-n` | `{` `}` | Last match of the previous command, first of the next |
| | `TAB`, `SPC` | `SPC`, `TAB` | Select or unselect, and move down to the next match (`select_moves` changes that) |
| `u` | `C-k` | `u` | Unselect everything |
| `a` | `M-a` | `a` | Select every match shown (at this depth, under the filter) |
| `i` | `M-i` | `~` | Invert the selection |
| | `RET` | `RET` | Insert the selected matches, in the order selected; or the current one |
| `w` | `M-w` | `y` | Copy to the clipboard instead, on one line and never quoted |
| `/` | `C-s` | `/` | Filter: type to narrow the matches (fuzzy; exact case if you type a capital) |
| `j` | `C-j` | `f` | Jump: a letter appears on each visible match; type it |
| `1`–`9` | `+` `-`, `M-1`–`M-9` | `+` `-`, `1`–`9` | Show more or fewer kinds of match; a digit goes to that depth |
| `x` | `M-o` | `x` | Offer what the ignores leave out, or stop again |
| `h` | `?` | `?` | Show or hide the list of keys |
| `q` | `C-g`, `ESC` | `q`, `ESC` | Cancel (the first press only drops a filter) |

The single keys work with either keymap, which wins where both bind a key
(vi's `j`, `f` and `u`); `single_keys = false` turns them off.

While you type a filter, keys that produce a character go to the filter, and
the others still work. `RET` stops the typing and keeps the filter, so the
single keys are commands again; the filter key goes back to typing it.

The picker starts on the match nearest the prompt. What is inserted is quoted
for the shell where it needs to be.

## Configuration

`~/.config/plucky/config.toml`, or the file named by `PLUCKY_CONFIG`. It holds
only what differs from the built-in configuration; `plucky config` prints that,
with a description of every setting. In short:

```toml
keymap = "vi"
depth = 2                       # start by showing matchers up to depth 2
select_moves = "follow"         # after selecting: "down", "up", "follow", "stay"
help = true                     # list the keys from the start

[keys]
"e" = "insert:$EDITOR {}"      # insert the matches inside other text

[[matcher]]
name = "failed-test"
depth = 1
command = '^cargo test'         # only in the output of this command
begin = '^failures:$'           # only between these two lines
end = '^test result'
pattern = '^\s+(\S+)$'          # the capture group is what gets picked

[[matcher]]
name = "hash"                   # a built-in one, by name: change what you
depth = 1                       # give and keep the rest,

[[matcher]]
name = "number"
enabled = false                 # or switch it off

[[ignore]]
name = "prose"                  # never offer these, on top of the built-in
pattern = '\b(?:and/or|n/a)\b'  # ignores
```

- **Depths.** Each matcher has a depth. The picker opens showing depths up to
  `depth`, and `+` and `-` change that while it is open. Give depth 1 to what
  you pick most often.
- **Ignores.** An `[[ignore]]` names text that no matcher should offer: what
  its pattern finds, or what the pattern's groups find. Yours are added to
  the built-in ones, which so far are only the advice git prints with its
  status (`and/or`, `add/rm`, `create/copy`), known by a few words either
  side. The same words anywhere else are still offered, and `x` in the picker
  switches the ignores off and on.
- **Lines.** A pattern sees one line at a time, where a line is what the
  program printed up to a line break, however many screen rows it wrapped
  over. So a long path that wrapped is still one match.
- **Overlaps.** The lower depth wins, then a matcher tied to a command, then
  the longer match.

## How the watcher works

- One thread reads the shell's output and writes it to the terminal. It also
  copies it to a queue, and that is all it does. Another thread takes the
  queue and updates the model. So parsing never delays what you see, unless
  the model falls 16 MB behind, when output waits for it.
- The model is a grid for the screen and a list of text lines for the
  scrollback (50,000 rows unless `--history` says otherwise). It keeps text
  and which rows wrap into the next; colours are parsed and dropped. The
  alternate screen is not modelled: what a full-screen program draws is
  ignored, and the picker's own drawing with it.
- Escape sequences are parsed by the `vte` crate. Plain text between
  sequences skips the parser and goes into the grid a run at a time.
- The shell marks each command with OSC 133 sequences, the same ones iTerm2,
  kitty and others use, so they do no harm when they reach the real terminal.
  From them the model knows each command's line, output, directory and exit
  status. Nothing depends on them except matchers with `command`.
- When the window changes size, what is on screen is re-wrapped to the new
  width, as terminals do.
- The picker talks to the watcher over a Unix socket that only you can open.

## Performance

Measured on an Apple M5, macOS, optimised build
(`cargo test --release --test perf -- --ignored --nocapture --test-threads=1`):

| | |
|---|---|
| Key press to echo | 3 µs direct, 8 µs watched (99th percentile 28 µs) |
| `cat` of 256 MB, plain text, to a reader that discards it | 177 MB/s direct, 166 MB/s watched |
| The same, coloured listing | 165 MB/s direct, 152 MB/s watched |
| Model alone, one core | 340–370 MB/s for text, 210 MB/s for wide characters |
| Snapshot of 50,000 lines | 5 ms |
| Picker open on 40,000 lines with 120,000 file-like strings | 60 ms |

The throughput figures are the worst case: the reader does nothing with the
bytes, so every cost of the extra hop shows. What is left is the second
pseudo-terminal itself, which any tool of this kind pays, tmux included: a
watcher that keeps no model at all is no faster. A real terminal that parses
and draws is slower than either figure, and then it is the limit.

Two things got it there, and three did not help (the `compare_variants`
measurement is how to try another):

- The copying loop never waits on the terminal while the command has output,
  nor on the command while the terminal has room. Taking them in turn cost a
  tenth of the throughput.
- The model is not woken for every read, only when 64 KB has built up or the
  picker asks for a snapshot. In ordinary use it does not run at all until
  then.
- A second thread for writing was much slower (one wake-up per read);
  spinning in place of sleeping, and a lower priority for the model's
  thread, made no difference that could be measured.

## Tests

```
cargo test
```

| File | What it covers |
|---|---|
| `tests/term.rs` | The model: hand-written cases; 1,500 random streams compared with the `vt100` crate as an independent emulator; scrollback compared the same way; chunk boundaries; random resizes; random bytes |
| `tests/watch.rs` | The watcher on real pseudo-terminals: bytes identical with and without it, exit status, terminal settings, window size, signals, and a bash session watched command by command |
| `tests/pick.rs` | Configuration, matchers, every key, and what is drawn, without a terminal |
| `tests/e2e.rs` | A watched bash, the key binding, the picker, and the result on the command line |
| `tests/perf.rs` | The measurements above |

The comparison with `vt100` leaves out a few cases where emulators disagree
with each other (for example whether a line feed cancels a pending wrap);
there this follows xterm, and the test file says where.

## Known limits

- bash only. The tests run on macOS and Linux; in daily use it has only been
  tried in iTerm2 on macOS.
- While the picker is open the prompt line itself is not shown: bash clears
  it before running a key binding and draws it again afterwards. On a full
  screen the status line sits on that row.
- The picker shows the text without its colours.
- Prompt text is matched like any other text.
- A multi-line command is kept with its continuation prompts (`> `).
- Keys typed after Enter, before the picker has closed, are lost.
- Over ssh the remote output is kept, but its commands are not marked
  unless the remote shell sends the marks too.
- The scrollback is not re-wrapped when the window changes width; its lines
  stay whole, so matching is unaffected.
- `vte` 0.15.0 drops the character that follows one split across two reads.
  The watcher never gives it a split character; see `Watcher::feed`.

## Licence

Licensed under either of the [Apache License, Version 2.0](LICENSE-APACHE) or
the [MIT licence](LICENSE-MIT), at your option. Unless you say otherwise, any
contribution you submit for inclusion is licensed the same way, with no
further terms.
