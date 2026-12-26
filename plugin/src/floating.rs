//! The quest card as a floating panel: the user drags it, and collapses it to
//! its header. The host tells a Wasm plugin neither where the panel is nor
//! whether it is collapsed, so both last only while the panel is open, and this
//! module never calls `set-floating-panel`, which would reset the collapse.
//! A host that refuses the panel gets the docked card instead.

use crate::{host::ui, *};

/// What the panel shows. The host keeps only the header when it is collapsed.
pub(crate) struct View {
   /// The state word, drawn where a panel title would be.
   pub(crate) state: String,
   /// Done out of total, failed, time left and Orbs.
   pub(crate) counts: String,
   /// Pause, or resume and stop.
   pub(crate) controls: Vec<PanelButton>,
   pub(crate) lines: Vec<String>,
   pub(crate) progress: Option<(f32, String)>,
   /// Close.
   pub(crate) actions: Vec<PanelButton>,
}

/// The expanded card's content, rearranged for a header and a body.
pub(crate) fn view(active_list: &[Active]) -> View {
   let card = card(active_list, true);
   // A badge title is one state, "badge · paused". A queue title is the state
   // followed by its slot counts and Orbs, and only the Orbs stay.
   let (state, orbs) = match card.title.split_once(" · ") {
      Some((state, rest)) if badge::snapshot().is_none() => {
         (state, rest.split(" · ").find(|part| part.starts_with('🔮')))
      },
      _ => (card.title.as_str(), None),
   };
   let state = state.to_owned();
   // Done out of total and the time left, which the bar only reads to screen
   // readers, then the Orbs.
   let done = card.progress.as_ref().map(|bar| [bar.start.as_str(), bar.end.as_str()]);
   let orbs = orbs.map(|orbs| format!("{} 🔮", orbs.trim_start_matches("🔮 ")));
   let counts = done
      .into_iter()
      .flatten()
      .chain(orbs.as_deref())
      .filter(|part| !part.is_empty())
      .map(|part| format!("· {part}"))
      .collect::<Vec<_>>()
      .join(" ");
   let (mut controls, actions): (Vec<_>, Vec<_>) = card
      .buttons
      .into_iter()
      // The host's × does what `close` does on the docked card.
      .filter(|button| ![Hook::Details, Hook::Close].into_iter().any(|hook| button.tag == u32::from(hook)))
      .partition(|button| [Hook::Pause, Hook::Resume, Hook::Stop].into_iter().any(|hook| button.tag == u32::from(hook)));
   // Resume takes the place pause had. The controls sit right after the counts, so stop goes first.
   controls.sort_by_key(|button| button.tag == u32::from(Hook::Resume));
   View {
      state,
      counts,
      controls,
      lines: card.subtitle.lines().map(str::to_owned).collect(),
      progress: card.progress.map(|bar| {
         let label = if bar.end.is_empty() { bar.start } else { format!("{} · {}", bar.start, bar.end) };
         (bar.value, label)
      }),
      actions,
   }
}

enum Spec {
   Part(ui::Component),
   Bar(ui::Progress),
}

/// A container whose children are updated in place while their tags and kinds
/// stay the same, so a press is not lost to a redraw.
struct Slot {
   node: ui::Node,
   children: Vec<(u32, String, ui::Node)>,
}

impl Slot {
   fn new(component: ui::Component) -> Result<Self, ui::UiError> {
      Ok(Self { node: ui::Node::create(Hook::Window.into(), &component)?, children: Vec::new() })
   }

   fn fill(&mut self, wanted: Vec<(u32, Spec)>) -> Result<(), ui::UiError> {
      // The kind is the part of the `Debug` text before the payload.
      let wanted: Vec<_> = wanted
         .into_iter()
         .map(|(tag, spec)| {
            let seen = match &spec {
               Spec::Part(component) => format!("{component:?}"),
               Spec::Bar(progress) => format!("{progress:?}"),
            };
            (tag, seen, spec)
         })
         .collect();
      let kind = |seen: &str| seen.split(['(', '{', ' ']).next().unwrap_or_default().to_owned();
      let same = self.children.len() == wanted.len()
         && self.children.iter().zip(&wanted)
            .all(|((tag, seen, _), (new_tag, new_seen, _))| tag == new_tag && kind(seen) == kind(new_seen));
      if same {
         for ((_, seen, node), (_, new_seen, spec)) in self.children.iter_mut().zip(wanted) {
            if *seen == new_seen {
               continue;
            }
            match &spec {
               Spec::Part(component) => node.update(component)?,
               Spec::Bar(progress) => node.update_progress(progress)?,
            }
            *seen = new_seen;
         }
         return Ok(());
      }
      for (_, _, node) in self.children.drain(..) {
         self.node.remove(&node);
      }
      for (tag, seen, spec) in wanted {
         let node = match &spec {
            Spec::Part(component) => ui::Node::create(tag, component)?,
            Spec::Bar(progress) => ui::Node::create_progress(tag, progress)?,
         };
         self.node.insert(&node, None);
         self.children.push((tag, seen, node));
      }
      Ok(())
   }
}

struct Open {
   header: Slot,
   info: Slot,
   actions: Slot,
   /// Dropping it closes the panel.
   _mounted: ui::Mounted,
}

thread_local! {
   static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
   /// The user closed the panel. It stays closed until they ask for it again.
   static DISMISSED: Cell<bool> = const { Cell::new(false) };
   /// The host refused the panel, so the docked card is in use.
   static REFUSED: Cell<bool> = const { Cell::new(false) };
}

fn stack(gap: ui::Space, align: ui::Align) -> ui::Stack {
   ui::Stack { gap, align, wrap: false }
}

fn text(value: String, style: ui::TextStyle) -> (u32, Spec) {
   (Hook::Window.into(), Spec::Part(ui::Component::Text(ui::Text { value, style, color: None })))
}

const PAUSE_ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M7 5h3v14H7zm7 0h3v14h-3z"/></svg>"#;
const RESUME_ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M8 5l11 7-11 7z"/></svg>"#;
const STOP_ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M6 6h12v12H6z"/></svg>"#;

/// Where the panel opens: the bottom right of a window about 1430 by 1000. A
/// plugin cannot read the window size. The host keeps the card inside a smaller
/// window, and the user can drag it.
const OPEN_AT: (f32, f32) = (1080.0, 720.0);

/// A header button's label is larger and heavier than the status text and a
/// plugin cannot change its size, so the header shows a small muted glyph. The
/// label is what a build without icons draws.
fn control(button: PanelButton) -> (u32, Spec) {
   let svg = if button.tag == u32::from(Hook::Pause) {
      PAUSE_ICON
   } else if button.tag == u32::from(Hook::Resume) {
      RESUME_ICON
   } else {
      STOP_ICON
   };
   let component = ui::Component::Button(ui::Button {
      label: button.label,
      icon: Some(ui::Icon::Svg(svg.to_owned())),
      style: ui::ButtonStyle::Icon,
      active: false,
      disabled: false,
   });
   (button.tag, Spec::Part(component))
}

fn button(button: PanelButton, style: ui::ButtonStyle) -> (u32, Spec) {
   let component = ui::Component::Button(ui::Button {
      label: button.label,
      icon: None,
      style,
      active: false,
      disabled: false,
   });
   (button.tag, Spec::Part(component))
}

fn fill(header: &mut Slot, info: &mut Slot, actions: &mut Slot, view: View) -> Result<(), ui::UiError> {
   let mut head = vec![text(view.state, ui::TextStyle::Body)];
   if !view.counts.is_empty() {
      head.push(text(view.counts, ui::TextStyle::Label));
   }
   head.extend(view.controls.into_iter().map(control));
   header.fill(head)?;
   // Rows are as small as the header counts.
   let mut body: Vec<_> = view.lines.into_iter().map(|line| text(line, ui::TextStyle::Label)).collect();
   if let Some((value, label)) = view.progress {
      body.push((Hook::Window.into(), Spec::Bar(ui::Progress { value, label })));
   }
   info.fill(body)?;
   actions.fill(view.actions.into_iter().map(|action| button(action, ui::ButtonStyle::Secondary)).collect())
}

fn open(view: View) -> Result<Open, ui::UiError> {
   let mut header = Slot::new(ui::Component::Row(stack(ui::Space::Sm, ui::Align::Center)))?;
   let root = Slot::new(ui::Component::Column(stack(ui::Space::Sm, ui::Align::Stretch)))?;
   let mut info = Slot::new(ui::Component::Column(stack(ui::Space::Xs, ui::Align::Stretch)))?;
   let mut actions = Slot::new(ui::Component::Row(stack(ui::Space::Sm, ui::Align::Center)))?;
   root.node.insert(&info.node, None);
   root.node.insert(&actions.node, None);
   fill(&mut header, &mut info, &mut actions, view)?;
   let look = ui::FloatingPanel {
      at: Some(OPEN_AT),
      minimized: true,
      drag_anywhere: false,
      minimizable: true,
      closable: true,
      max_height: ui::PanelHeight::Standard,
      // As wide as its widest row, so no state or count runs past the card.
      width: ui::PanelWidth::Fit,
      min_width: None,
      max_width: None,
   };
   // A title cannot change after the panel opens, so the header draws the state.
   let mounted = ui::open_floating_panel("", look, &root.node, Some(&header.node))?;
   Ok(Open { header, info, actions, _mounted: mounted })
}

/// Shows `view`, or closes the panel without one. False means this build has no
/// floating panels and the caller draws the docked card.
pub(crate) fn draw(view: Option<View>) -> bool {
   if REFUSED.get() {
      return false;
   }
   let Some(view) = view else {
      DISMISSED.set(false);
      OPEN.with_borrow_mut(|slot| *slot = None);
      return true;
   };
   if DISMISSED.get() {
      return true;
   }
   let drawn = OPEN.with_borrow_mut(|slot| match slot {
      Some(panel) => fill(&mut panel.header, &mut panel.info, &mut panel.actions, view),
      None => open(view).map(|panel| *slot = Some(panel)),
   });
   let Err(err) = drawn else {
      return true;
   };
   log(Level::Warn, &format!("no floating panel on this build: {}", err.name()));
   REFUSED.set(true);
   OPEN.with_borrow_mut(|slot| *slot = None);
   false
}

/// The user pressed the panel's close control.
pub(crate) fn dismissed() {
   DISMISSED.set(true);
   OPEN.with_borrow_mut(|slot| *slot = None);
   toast("Panel closed. /phoenix status opens it again.");
}

/// The user asked for the panel.
pub(crate) fn reopen() {
   DISMISSED.set(false);
}
