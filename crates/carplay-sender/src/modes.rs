//! Who has the main screen and main audio, and which app states are active
//! (libs/session "Modes"). The phone is the arbiter: the head unit asks with
//! `changeModes`, and the phone's answer or its `modesChanged` says who has
//! what.

use plist::{Dictionary, Value};

use crate::plists::{as_int, dict, get_array, get_int, int};

pub const MAIN_SCREEN: i64 = 1;
pub const MAIN_AUDIO: i64 = 2;
pub const SPEECH: i64 = 1;
pub const PHONE_CALL: i64 = 2;
pub const TURN_BY_TURN: i64 = 3;

pub const NOBODY: i64 = 0;
pub const CONTROLLER: i64 = 1;
pub const ACCESSORY: i64 = 2;

pub const TAKE: i64 = 1;
pub const UNTAKE: i64 = 2;
pub const BORROW: i64 = 3;
pub const UNBORROW: i64 = 4;

pub const NICE_TO_HAVE: i64 = 100;
pub const USER_INITIATED: i64 = 500;
pub const ANYTIME: i64 = 100;
pub const NEVER: i64 = 1000;

pub const SPEECH_NONE: i64 = -1;

const CONSTRAINT_KEYS: [&str; 4] = [
    "transferPriority",
    "takeConstraint",
    "borrowConstraint",
    "unborrowConstraint",
];

/// A priority meets a constraint when the constraint is below "never" and
/// the priority is at least the constraint.
pub fn meets(priority: i64, constraint: i64) -> bool {
    constraint < NEVER && priority >= constraint
}

fn other(entity: i64) -> i64 {
    if entity == CONTROLLER {
        ACCESSORY
    } else {
        CONTROLLER
    }
}

fn entity_name(entity: i64) -> &'static str {
    match entity {
        CONTROLLER => "phone",
        ACCESSORY => "head unit",
        _ => "nobody",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resource {
    pub user: i64,
    pub owner: i64,
    pub take_constraint: i64,
    pub borrow_constraint: i64,
    pub unborrow_constraint: i64,
    pub borrows: i64,
}

impl Resource {
    fn taken_by(entity: i64, take_constraint: i64, borrow_constraint: i64) -> Self {
        Self {
            user: entity,
            owner: entity,
            take_constraint,
            borrow_constraint,
            unborrow_constraint: ANYTIME,
            borrows: 0,
        }
    }

    fn unclaimed() -> Self {
        Self::taken_by(NOBODY, ANYTIME, ANYTIME)
    }

    /// `entity` borrows it from the other side.
    fn borrowed_by(&self, entity: i64) -> bool {
        self.user == entity && self.owner == other(entity) && self.owner != NOBODY
    }

    pub fn summary(&self) -> String {
        if self.user == self.owner {
            entity_name(self.user).to_owned()
        } else {
            format!(
                "{} (borrowed from the {}, {} open)",
                entity_name(self.user),
                entity_name(self.owner),
                self.borrows
            )
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Modes {
    pub screen: Resource,
    pub audio: Resource,
    pub phone_call: i64,
    pub turn_by_turn: i64,
    pub speech_entity: i64,
    pub speech_mode: i64,
}

impl Default for Modes {
    /// Before `/info`: the phone has taken both, all constraints 100.
    fn default() -> Self {
        let phone = Resource::taken_by(CONTROLLER, ANYTIME, ANYTIME);
        Self {
            screen: phone,
            audio: phone,
            phone_call: NOBODY,
            turn_by_turn: NOBODY,
            speech_entity: NOBODY,
            speech_mode: SPEECH_NONE,
        }
    }
}

fn dicts<'a>(dict: &'a Dictionary, key: &str) -> impl Iterator<Item = &'a Dictionary> {
    get_array(dict, key).iter().filter_map(Value::as_dictionary)
}

fn has_any(entry: &Dictionary, keys: &[&str]) -> bool {
    keys.iter().any(|k| entry.contains_key(k))
}

fn as_bool(value: &Value) -> Option<bool> {
    value.as_boolean().or_else(|| as_int(value).map(|n| n != 0))
}

impl Modes {
    /// The state for a receiver whose `/info` `modes` is given. No checks
    /// apply: entries that do not fit are skipped.
    pub fn from_info(modes: Option<&Dictionary>) -> Self {
        let mut state = Self::default();
        let Some(modes) = modes else {
            return state;
        };
        for entry in dicts(modes, "initialPermanentEntity") {
            let Some(resource) = get_int(entry, "resourceID").and_then(|id| state.resource_mut(id))
            else {
                continue;
            };
            match get_int(entry, "permanentEntity") {
                Some(CONTROLLER) => *resource = Resource::taken_by(CONTROLLER, ANYTIME, ANYTIME),
                Some(ACCESSORY) => {
                    *resource = Resource::taken_by(
                        ACCESSORY,
                        get_int(entry, "takeConstraint").unwrap_or(ANYTIME),
                        get_int(entry, "borrowConstraint").unwrap_or(ANYTIME),
                    )
                }
                _ => {}
            }
        }
        for entry in dicts(modes, "resources") {
            let Some(resource) = get_int(entry, "resourceID").and_then(|id| state.resource_mut(id))
            else {
                continue;
            };
            match get_int(entry, "transferType") {
                Some(TAKE) => {
                    *resource = Resource::taken_by(
                        ACCESSORY,
                        get_int(entry, "takeConstraint").unwrap_or(ANYTIME),
                        get_int(entry, "borrowConstraint").unwrap_or(ANYTIME),
                    )
                }
                Some(BORROW) if resource.owner == CONTROLLER || resource.owner == NOBODY => {
                    resource.user = ACCESSORY;
                    resource.owner = CONTROLLER;
                    resource.unborrow_constraint =
                        get_int(entry, "unborrowConstraint").unwrap_or(ANYTIME);
                    resource.borrows = 1;
                }
                _ => {}
            }
        }
        for entry in dicts(modes, "appStates") {
            let mut next = state.clone();
            if next.app_state(entry) {
                state = next;
            }
        }
        state
    }

    fn resource_mut(&mut self, id: i64) -> Option<&mut Resource> {
        match id {
            MAIN_SCREEN => Some(&mut self.screen),
            MAIN_AUDIO => Some(&mut self.audio),
            _ => None,
        }
    }

    pub fn resource(&self, id: i64) -> Option<&Resource> {
        match id {
            MAIN_SCREEN => Some(&self.screen),
            MAIN_AUDIO => Some(&self.audio),
            _ => None,
        }
    }

    /// True when the phone is the current user of `id`.
    pub fn phone_has(&self, id: i64) -> bool {
        self.resource(id).is_some_and(|r| r.user == CONTROLLER)
    }

    /// Applies a request from `actor` (`CONTROLLER` or `ACCESSORY`): app
    /// states, then resources, in order. Returns the new state, or `None` if
    /// any item is refused.
    pub fn apply(&self, actor: i64, request: &Dictionary) -> Option<Modes> {
        let mut next = self.clone();
        for entry in get_array(request, "appStates") {
            if !next.app_state(entry.as_dictionary()?) {
                return None;
            }
        }
        for entry in get_array(request, "resources") {
            next.transfer(actor, entry.as_dictionary()?)?;
        }
        Some(next)
    }

    /// One head-unit app state entry; false if refused.
    fn app_state(&mut self, entry: &Dictionary) -> bool {
        let state = || entry.get("state").and_then(as_bool);
        match get_int(entry, "appStateID") {
            Some(SPEECH) => match get_int(entry, "speechMode") {
                Some(mode @ (1 | 2)) => {
                    self.speech_entity = ACCESSORY;
                    self.speech_mode = mode;
                }
                Some(_) => {
                    self.speech_entity = NOBODY;
                    self.speech_mode = SPEECH_NONE;
                }
                None => return false,
            },
            Some(PHONE_CALL) => match state() {
                Some(true) if self.phone_call == CONTROLLER => return false,
                Some(true) => self.phone_call = ACCESSORY,
                Some(false) if self.phone_call == ACCESSORY => self.phone_call = NOBODY,
                Some(false) => {}
                None => return false,
            },
            Some(TURN_BY_TURN) => match state() {
                Some(true) => self.turn_by_turn = ACCESSORY,
                Some(false) if self.turn_by_turn == ACCESSORY => self.turn_by_turn = NOBODY,
                Some(false) => {}
                None => return false,
            },
            _ => return false,
        }
        true
    }

    /// One resource entry; `None` if refused.
    fn transfer(&mut self, actor: i64, entry: &Dictionary) -> Option<()> {
        let theirs = other(actor);
        let resource = self.resource_mut(get_int(entry, "resourceID")?)?;
        let field = |key| get_int(entry, key);
        match get_int(entry, "transferType")? {
            TAKE => {
                let p = field("transferPriority")?;
                let take = field("takeConstraint")?;
                let borrow = field("borrowConstraint")?;
                let accepted = if resource.user == actor && resource.owner == actor {
                    true
                } else if resource.borrowed_by(theirs) && resource.owner == actor {
                    meets(p, resource.unborrow_constraint)
                } else {
                    meets(p, resource.take_constraint)
                };
                if !accepted {
                    return None;
                }
                *resource = Resource::taken_by(actor, take, borrow);
            }
            UNTAKE => {
                if has_any(entry, &CONSTRAINT_KEYS) {
                    return None;
                }
                if resource.owner == actor {
                    *resource = Resource::unclaimed();
                }
            }
            BORROW => {
                let p = field("transferPriority")?;
                let unborrow = field("unborrowConstraint")?;
                if has_any(entry, &["takeConstraint", "borrowConstraint"]) {
                    return None;
                }
                if resource.borrowed_by(actor) {
                    resource.borrows += 1;
                } else if resource.owner == actor {
                    return None;
                } else if meets(p, resource.borrow_constraint) {
                    resource.user = actor;
                    resource.owner = theirs;
                    resource.unborrow_constraint = unborrow;
                    resource.borrows = 1;
                } else {
                    return None;
                }
            }
            UNBORROW => {
                if has_any(entry, &CONSTRAINT_KEYS) {
                    return None;
                }
                if resource.borrowed_by(actor) {
                    resource.borrows -= 1;
                    if resource.borrows <= 0 {
                        resource.user = theirs;
                        resource.owner = theirs;
                        resource.unborrow_constraint = ANYTIME;
                        resource.borrows = 0;
                    }
                } else if resource.borrowed_by(theirs) {
                    return None;
                }
            }
            _ => return None,
        }
        Some(())
    }

    /// The phone's view on the wire: `modesChanged` params, and the params
    /// of a `changeModes` answer.
    pub fn view(&self) -> Value {
        let resource = |id, r: &Resource| {
            // An unclaimed resource reads as the phone's.
            let (entity, permanent) = if r.user == NOBODY && r.owner == NOBODY {
                (CONTROLLER, CONTROLLER)
            } else {
                (r.user, r.owner)
            };
            dict([
                ("resourceID", int(id)),
                ("entity", int(entity)),
                ("permanentEntity", int(permanent)),
            ])
        };
        dict([
            (
                "resources",
                Value::Array(vec![
                    resource(MAIN_SCREEN, &self.screen),
                    resource(MAIN_AUDIO, &self.audio),
                ]),
            ),
            (
                "appStates",
                Value::Array(vec![
                    dict([
                        ("appStateID", int(PHONE_CALL)),
                        ("entity", int(self.phone_call)),
                    ]),
                    dict([
                        ("appStateID", int(TURN_BY_TURN)),
                        ("entity", int(self.turn_by_turn)),
                    ]),
                    dict([
                        ("appStateID", int(SPEECH)),
                        ("entity", int(self.speech_entity)),
                        ("speechMode", int(self.speech_mode)),
                    ]),
                ]),
            ),
        ])
    }

    /// Applies the head unit's `changeModes` and returns the answer body:
    /// `{status: 0, params}` if accepted, `{status: 1}` if refused.
    pub fn change_modes(&mut self, request: &Dictionary) -> Value {
        match self.apply(ACCESSORY, request) {
            Some(next) => {
                *self = next;
                dict([("status", int(0)), ("params", self.view())])
            }
            None => dict([("status", int(1))]),
        }
    }

    /// The phone takes `resource` with priority 500 (user initiated) and
    /// constraints 100 and 100. Returns the `modesChanged` params if
    /// accepted, `None` (state unchanged) if refused.
    pub fn phone_take(&mut self, resource: i64) -> Option<Value> {
        let request = take_request(resource, USER_INITIATED, ANYTIME, ANYTIME);
        let next = self.apply(CONTROLLER, &request)?;
        *self = next;
        Some(self.view())
    }

    pub fn summary(&self) -> String {
        format!(
            "screen: {}, audio: {}, speech: {} (mode {}), phone call: {}, turn by turn: {}",
            self.screen.summary(),
            self.audio.summary(),
            entity_name(self.speech_entity),
            self.speech_mode,
            entity_name(self.phone_call),
            entity_name(self.turn_by_turn),
        )
    }
}

/// A request taking one resource.
pub fn take_request(resource: i64, priority: i64, take: i64, borrow: i64) -> Dictionary {
    let entry = dict([
        ("resourceID", int(resource)),
        ("transferType", int(TAKE)),
        ("transferPriority", int(priority)),
        ("takeConstraint", int(take)),
        ("borrowConstraint", int(borrow)),
    ]);
    dict([("resources", Value::Array(vec![entry]))])
        .into_dictionary()
        .expect("a dictionary")
}

/// The body of a `modesChanged` command.
pub fn modes_changed(params: Value) -> Value {
    dict([
        ("type", Value::String("modesChanged".into())),
        ("params", params),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peugeot_start_then_phone_takes_screen_and_audio() {
        let info = take_request(MAIN_SCREEN, USER_INITIATED, USER_INITIATED, ANYTIME);
        let mut modes = Modes::from_info(Some(&info));
        assert_eq!(modes.screen.user, ACCESSORY);
        assert_eq!(modes.screen.take_constraint, USER_INITIATED);
        assert!(modes.phone_take(MAIN_SCREEN).is_some());
        assert!(modes.phone_has(MAIN_SCREEN));
        assert!(modes.phone_take(MAIN_AUDIO).is_some());
        assert!(modes.phone_has(MAIN_AUDIO));
    }

    #[test]
    fn never_constraint_refuses_the_phone() {
        let mut modes = Modes::default();
        let answer = modes.change_modes(&take_request(MAIN_SCREEN, USER_INITIATED, NEVER, NEVER));
        assert_eq!(
            answer.as_dictionary().and_then(|d| get_int(d, "status")),
            Some(0)
        );
        let before = modes.clone();
        assert!(modes.phone_take(MAIN_SCREEN).is_none());
        assert_eq!(modes, before);
    }
}
