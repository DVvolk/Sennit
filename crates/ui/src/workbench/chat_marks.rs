//! Keeping order in many chats: pins, the archive, tags, and bookmarks on messages.
use super::chat_log::ChatLog;
use super::palette::Pick;
use super::Workbench;
use crate::chat_times;
use crate::widgets::{chip, icon_button};
use gpui_kit::assets::IconName;
use gpui_kit::component::*;
use gpui_kit::*;
use store::{Bookmark, Chat, Message};

actions!(chat_marks, [ShowBookmarks]);

/// Most tags offered below the search box.
const TAGS_SHOWN: usize = 12;
/// Longest tag, and most of them on one chat.
const MAX_TAG: usize = 30;
const MAX_TAGS: usize = 10;
/// How much of a message its bookmark shows, in characters.
const START: usize = 44;

/// What the chat list is searched for: `#tag` for the tags there are, the rest as text.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Query {
    pub tags: Vec<String>,
    pub text: String,
}

impl Query {
    /// A word like `#12` that is no tag is looked for as it is.
    pub(super) fn read(typed: &str, known: &[String]) -> Self {
        let mut query = Query::default();
        let mut rest = Vec::new();
        for word in typed.split_whitespace() {
            let tag = word.strip_prefix('#').and_then(|t| find(known, t));
            match tag {
                Some(tag) => query.tags.push(tag.clone()),
                None => rest.push(word),
            }
        }
        query.text = if query.tags.is_empty() {
            typed.trim().into()
        } else {
            rest.join(" ")
        };
        query
    }

    /// What to type for the same search with `tag` added, or without it if it is there.
    fn toggled(&self, tag: &str) -> String {
        let mut tags = self.tags.clone();
        match tags.iter().position(|t| same(t, tag)) {
            Some(i) => {
                tags.remove(i);
            }
            None => tags.push(tag.into()),
        }
        let words = tags.iter().map(|t| format!("#{t}"));
        let text = Some(self.text.clone()).filter(|t| !t.is_empty());
        words.chain(text).collect::<Vec<_>>().join(" ")
    }

    fn is_empty(&self) -> bool {
        self.tags.is_empty() && self.text.is_empty()
    }
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn find<'a>(tags: &'a [String], tag: &str) -> Option<&'a String> {
    tags.iter().find(|t| same(t, tag))
}

/// The tags in what the user typed: words, with or without `#`, commas or spaces between them.
pub(super) fn read_tags(typed: &str) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    for word in typed.split(|c: char| c.is_whitespace() || c == ',' || c == '#') {
        let tag: String = word.chars().take(MAX_TAG).collect();
        if !tag.is_empty() && find(&tags, &tag).is_none() {
            tags.push(tag);
        }
    }
    tags.truncate(MAX_TAGS);
    tags
}

/// `#bug #work`
pub(super) fn shown_tags(tags: &[String]) -> String {
    let words: Vec<String> = tags.iter().map(|t| format!("#{t}")).collect();
    words.join(" ")
}

/// Every tag in use, the ones on the most chats first.
pub(super) fn all_tags(chats: &[Chat]) -> Vec<String> {
    let mut count: Vec<(String, usize)> = Vec::new();
    for tag in chats.iter().flat_map(|c| &c.tags) {
        match count.iter_mut().find(|(t, _)| same(t, tag)) {
            Some((_, n)) => *n += 1,
            None => count.push((tag.clone(), 1)),
        }
    }
    count.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    count.into_iter().map(|(t, _)| t).collect()
}

/// Which main chats the list shows.
#[derive(Debug, Clone, Copy)]
struct Scope<'a> {
    /// The open project, unless the chats of all are wanted.
    pub project: Option<&'a str>,
    pub archive: bool,
    pub query: &'a Query,
}

impl Scope<'_> {
    fn shows(&self, chat: &Chat) -> bool {
        // A search goes through the archive as well.
        let place = !self.query.is_empty() || chat.archived == self.archive;
        let tagged = |t: &String| find(&chat.tags, t).is_some();
        place
            && self.query.tags.iter().all(tagged)
            && super::project::listed(chat.folder.as_deref(), self.project)
    }
}

/// The first words of a message, on one line.
pub(super) fn first_words(text: &str, most: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= most {
        return line;
    }
    let cut: String = line.chars().take(most).collect();
    format!("{}…", cut.trim_end())
}

fn bookmark_label(b: &Bookmark, now: i64) -> String {
    let when = chat_times::short(b.created_at, now);
    format!(
        "{} · {} · {when}",
        first_words(&b.start, START),
        first_words(&b.chat_title, 22)
    )
}

impl Workbench {
    pub(super) fn listed_chat(&self, id: i64) -> Option<Chat> {
        // The list may be searched, and then lacks most chats.
        let shown = self.chats.iter().find(|c| c.id == id).cloned();
        shown.or_else(|| {
            let all = self.db.list_chats().unwrap_or_default();
            all.into_iter().find(|c| c.id == id)
        })
    }

    /// The chats the list shows with their subagents, and how many there are of other projects.
    pub(super) fn listed_groups(&self) -> (Vec<(&Chat, Vec<&Chat>)>, usize) {
        let project = self.project();
        let here = Scope {
            project: project.as_deref(),
            archive: self.archive_shown,
            query: &self.chat_query,
        };
        let everywhere = Scope {
            project: None,
            ..here
        };
        let mut groups = super::subagents::grouped(&self.chats);
        groups.retain(|(c, _)| everywhere.shows(c));
        let elsewhere = groups.iter().filter(|(c, _)| !here.shows(c)).count();
        if !self.all_chats {
            groups.retain(|(c, _)| here.shows(c));
        }
        // Pinned ones first; both parts keep their order.
        groups.sort_by_key(|(c, _)| !c.pinned);
        (groups, elsewhere)
    }

    /// Whether the subagents of a chat show. While searching everything found does.
    pub(super) fn is_unfolded(&self, chat: i64) -> bool {
        !self.chat_query.text.is_empty() || self.open_groups.contains(&chat)
    }

    /// The rows of the list from top to bottom.
    pub(super) fn listed_ids(&self) -> Vec<i64> {
        let mut ids = Vec::new();
        for (chat, subs) in self.listed_groups().0 {
            ids.push(chat.id);
            if self.is_unfolded(chat.id) {
                ids.extend(subs.iter().map(|s| s.id));
            }
        }
        ids
    }

    /// Whether the list is being searched.
    pub(super) fn is_looking(&self) -> bool {
        !self.chat_query.is_empty()
    }

    pub(super) fn tags_of(&self, id: i64) -> Vec<String> {
        self.listed_chat(id).map(|c| c.tags).unwrap_or_default()
    }

    pub(super) fn toggle_pin(&mut self, id: i64, cx: &mut Context<Self>) {
        let pinned = self.listed_chat(id).is_some_and(|c| c.pinned);
        if let Err(e) = self.db.set_chat_pinned(id, !pinned) {
            self.notice = format!("Could not pin the chat: {e}");
        }
        self.refresh_chats(cx);
    }

    /// Puts a chat away, or takes it out again. Its tab closes; a reply it works on goes on.
    pub(super) fn toggle_archived(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let archive = !self.listed_chat(id).is_some_and(|c| c.archived);
        if let Err(e) = self.db.set_chat_archived(id, archive) {
            self.notice = format!("Could not archive the chat: {e}");
            return;
        }
        self.refresh_chats(cx);
        if archive {
            self.close_chat_tab(Some(id), window, cx);
            self.info_notice =
                "Archived. You find it by searching, or with the button below the chat list."
                    .into();
        }
    }

    /// Adds `tag` to what the list is searched for, or takes it out.
    fn toggle_tag_search(&mut self, tag: &str, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.chat_query.toggled(tag);
        self.search_input
            .update(cx, |s, cx| s.set_value(typed, window, cx));
        // Setting the value does not count as typing.
        self.refresh_chats(cx);
    }

    /// The tags to search by, below the search box.
    pub(super) fn tag_row(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.chat_tags.is_empty() {
            return None;
        }
        let theme = cx.theme().clone();
        let mut row = div().flex().flex_wrap().gap_1().px_3().pb_2();
        for (i, tag) in self.chat_tags.iter().take(TAGS_SHOWN).enumerate() {
            let on = find(&self.chat_query.tags, tag).is_some();
            let name = tag.clone();
            let press = cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| {
                this.toggle_tag_search(&name, window, cx)
            });
            let face = chip(("chat-tag", i), format!("#{tag}"), on, &theme, press);
            row = row.child(face.h(px(20.)).px_1p5());
        }
        Some(row)
    }

    pub(super) fn toggle_bookmark(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(m) = self.messages.iter_mut().find(|m| m.id == id) else {
            return;
        };
        match self.db.set_bookmark(id, !m.bookmarked) {
            Ok(()) => m.bookmarked = !m.bookmarked,
            Err(e) => self.notice = format!("Could not save the bookmark: {e}"),
        }
        cx.notify();
    }

    /// Lists the bookmarks of all chats; picking one goes to the message.
    pub(crate) fn show_bookmarks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let all = self.db.bookmarks().unwrap_or_default();
        if all.is_empty() {
            self.info_notice =
                "No bookmarks yet. Point at a message in a chat and press its bookmark button."
                    .into();
            cx.notify();
            return;
        }
        let now = crate::usage::now();
        let rows: Vec<Pick> = all
            .iter()
            .map(|b| {
                let (chat, message) = (b.chat, b.message);
                Pick::new(
                    IconName::Bookmark,
                    bookmark_label(b, now),
                    move |this, w, cx| this.open_message(chat, message, w, cx),
                )
                .keywords([b.start.clone(), b.chat_title.clone()])
            })
            .collect();
        let title = format!("Bookmarks ({}). Type to search…", rows.len());
        self.open_picks(title, rows, window, cx);
    }
}

/// The button of a message that bookmarks it.
pub(super) fn bookmark_button(m: &Message, cx: &mut Context<ChatLog>) -> AnyElement {
    let id = m.id;
    let (icon, tip) = if m.bookmarked {
        (IconName::BookmarkCheck, "Remove the bookmark")
    } else {
        (IconName::Bookmark, "Bookmark, to find it again")
    };
    icon_button(("bookmark", id as usize), icon, tip)
        .xsmall()
        .on_click(cx.listener(move |this, _, _, cx| {
            this.wb.update(cx, |wb, cx| wb.toggle_bookmark(id, cx)).ok();
        }))
        .into_any_element()
}

pub(crate) fn register(root: Stateful<Div>, cx: &mut Context<Workbench>) -> Stateful<Div> {
    root.on_action(
        cx.listener(|this, _: &ShowBookmarks, window, cx| this.show_bookmarks(window, cx)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(list: &[&str]) -> Vec<String> {
        list.iter().map(|t| t.to_string()).collect()
    }

    fn chat(folder: &str, archived: bool, tags: &[&str]) -> Chat {
        Chat {
            id: 1,
            title: "t".into(),
            parent: None,
            folder: Some(folder.into()),
            pinned: false,
            archived,
            tags: words(tags),
            updated_at: 0,
        }
    }

    #[core::prelude::v1::test]
    fn only_tags_there_are_count_as_tags_in_a_search() {
        let known = words(&["Bug", "work"]);
        let q = Query::read(" #bug  slow   list #12 ", &known);
        assert_eq!(
            (q.tags, q.text.as_str()),
            (words(&["Bug"]), "slow list #12")
        );
        // Without a tag the text stays as typed.
        assert_eq!(Query::read(" a  b ", &known).text, "a  b");
        assert!(Query::read("  ", &known).is_empty());
    }

    #[core::prelude::v1::test]
    fn pressing_a_tag_adds_it_to_the_search_and_again_removes_it() {
        let known = words(&["bug", "work"]);
        let typed = Query::read("tea #bug", &known).toggled("work");
        assert_eq!(typed, "#bug #work tea");
        assert_eq!(Query::read(&typed, &known).toggled("BUG"), "#work tea");
        assert_eq!(Query::read("#bug", &known).toggled("bug"), "");
    }

    #[core::prelude::v1::test]
    fn reads_tags_however_they_are_typed() {
        assert_eq!(
            read_tags(" #bug, work Bug  #a#b "),
            ["bug", "work", "a", "b"]
        );
        assert!(read_tags(" , # ").is_empty());
        assert_eq!(read_tags(&"é".repeat(99))[0].chars().count(), MAX_TAG);
        let tags = words(&["bug", "work"]);
        assert_eq!(read_tags(&shown_tags(&tags)), tags);
    }

    #[core::prelude::v1::test]
    fn tags_in_use_most_come_first() {
        let chats = [
            chat("w", false, &["a", "b"]),
            chat("w", false, &["B", "c"]),
            chat("w", true, &["c", "b"]),
        ];
        assert_eq!(all_tags(&chats), ["b", "c", "a"]);
    }

    #[core::prelude::v1::test]
    fn the_archive_stays_out_of_the_list_but_not_out_of_a_search() {
        let (none, bug) = (Query::default(), Query::read("#bug", &words(&["bug"])));
        let scope = |archive, query| Scope {
            project: Some("w"),
            archive,
            query,
        };
        let (new, old) = (chat("w", false, &[]), chat("w", true, &["Bug"]));
        assert!(scope(false, &none).shows(&new) && !scope(false, &none).shows(&old));
        assert!(scope(true, &none).shows(&old) && !scope(true, &none).shows(&new));
        assert!(scope(false, &bug).shows(&old) && !scope(false, &bug).shows(&new));
        assert!(!scope(true, &none).shows(&chat("other", true, &[])));
    }

    #[core::prelude::v1::test]
    fn a_long_message_is_cut_to_its_first_words() {
        assert_eq!(first_words(" a\n b ", 5), "a b");
        assert_eq!(first_words("one two three", 8), "one two…");
    }
}
