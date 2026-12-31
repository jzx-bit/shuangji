use std::{env, mem};

use eframe::egui::{Context, Event, Id, ImeEvent, Key, Modifiers};

pub(super) struct ImeInput {
    x11: bool,
    focused: Option<Id>,
    composing: bool,
    composing_this_frame: bool,
}

impl ImeInput {
    pub fn new() -> Self {
        let x11 = env::var("XDG_SESSION_TYPE").map_or_else(
            |_| env::var_os("DISPLAY").is_some() && env::var_os("WAYLAND_DISPLAY").is_none(),
            |session| session == "x11",
        );
        Self {
            x11,
            focused: None,
            composing: false,
            composing_this_frame: false,
        }
    }

    pub fn update(&mut self, ctx: &Context) {
        let focused = ctx.memory(|memory| memory.focused());
        if focused != self.focused {
            self.focused = focused;
            self.composing = false;
        }
        ctx.input_mut(|input| self.normalize(&mut input.events));
    }

    pub fn composing_this_frame(&self) -> bool {
        self.composing_this_frame
    }

    pub fn plain_enter(&self, events: &[Event]) -> bool {
        !self.composing_this_frame
            && events.iter().any(|event| {
                matches!(
                    event,
                    Event::Key {
                        key: Key::Enter,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                        ..
                    }
                )
            })
    }

    fn normalize(&mut self, events: &mut [Event]) {
        self.composing_this_frame = self.composing;
        let mut disabled = false;
        for event in events {
            match event {
                Event::Ime(ImeEvent::Preedit(text)) => {
                    self.composing = !text.is_empty();
                    self.composing_this_frame |= self.composing;
                    disabled = false;
                }
                Event::Ime(ImeEvent::Disabled) => disabled = true,
                Event::Ime(ImeEvent::Commit(text)) => {
                    let has_text = !matches!(text.as_str(), "" | "\n" | "\r");
                    self.composing_this_frame |= has_text;
                    // XIM can send a standalone commit. egui 0.33 expects a composition cursor
                    // for IME commits, so send standalone commits through ordinary text input.
                    if self.x11 && !self.composing && has_text {
                        *event = Event::Text(mem::take(text));
                    }
                    self.composing = false;
                    disabled = false;
                }
                _ => {}
            }
        }
        // X11 can emit Disabled immediately before the final commit of a real composition.
        if disabled {
            self.composing = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_commits_become_text_and_composed_commits_stay_ime_events() {
        let mut ime = ImeInput::new();
        ime.x11 = true;
        let mut direct = [Event::Ime(ImeEvent::Commit("中文".into()))];
        ime.normalize(&mut direct);
        assert_eq!(direct, [Event::Text("中文".into())]);

        ime.normalize(&mut [Event::Ime(ImeEvent::Preedit("zhong".into()))]);
        let mut composing = [
            Event::Ime(ImeEvent::Disabled),
            Event::Ime(ImeEvent::Commit("中".into())),
        ];
        let expected = composing.clone();
        ime.normalize(&mut composing);
        assert_eq!(composing, expected);

        ime.normalize(&mut [Event::Ime(ImeEvent::Preedit("wen".into()))]);
        ime.normalize(&mut [Event::Ime(ImeEvent::Disabled)]);
        let mut next = [Event::Ime(ImeEvent::Commit("文".into()))];
        ime.normalize(&mut next);
        assert_eq!(next, [Event::Text("文".into())]);
    }

    #[test]
    fn enter_confirming_a_candidate_is_not_a_submit() {
        let enter = Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        for x11 in [true, false] {
            let mut ime = ImeInput::new();
            ime.x11 = x11;
            ime.normalize(&mut [Event::Ime(ImeEvent::Preedit("zhong".into()))]);
            let mut selection = [Event::Ime(ImeEvent::Commit("中".into())), enter.clone()];
            ime.normalize(&mut selection);
            assert!(!ime.plain_enter(&selection));
            let mut submit = [enter.clone()];
            ime.normalize(&mut submit);
            assert!(ime.plain_enter(&submit));
        }
    }
}
