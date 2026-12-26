//! Profiles, statuses, folders, buttons and everything else around the messages.

use super::*;
use tl::functions as f;

const FOREVER: i32 = i32::MAX;

pub fn seen(status: &tl::enums::UserStatus) -> Seen {
    use tl::enums::UserStatus as S;
    match status {
        S::Empty => Seen::Unknown,
        S::Online(s) => Seen::Online(s.expires as i64),
        S::Offline(s) => Seen::At(s.was_online as i64),
        S::Recently(_) => Seen::Recently,
        S::LastWeek(_) => Seen::Week,
        S::LastMonth(_) => Seen::Month,
    }
}

pub fn draft(d: &tl::enums::DraftMessage) -> String {
    match d {
        tl::enums::DraftMessage::Message(d) => d.message.clone(),
        tl::enums::DraftMessage::Empty(_) => String::new(),
    }
}

fn plain(t: &tl::enums::TextWithEntities) -> String {
    let tl::enums::TextWithEntities::Entities(t) = t;
    t.text.clone()
}

/// Byte ranges back to the units of Telegram.
pub fn entities(text: &str, styles: &[(usize, usize, Style)]) -> Vec<tl::enums::MessageEntity> {
    let units = |s: &str| s.encode_utf16().count() as i32;
    styles
        .iter()
        .filter_map(|(a, b, style)| {
            let (offset, length) = (units(&text[..*a]), units(&text[*a..*b]));
            Some(match style {
                Style::Bold => tl::types::MessageEntityBold { offset, length }.into(),
                Style::Italic => tl::types::MessageEntityItalic { offset, length }.into(),
                Style::Strike => tl::types::MessageEntityStrike { offset, length }.into(),
                Style::Code => tl::types::MessageEntityCode { offset, length }.into(),
                _ => return None,
            })
        })
        .collect()
}

/// Buttons under the message and buttons instead of the keyboard.
pub fn keys(markup: &tl::enums::ReplyMarkup) -> (Vec<Vec<Button>>, Option<Vec<Vec<String>>>) {
    use tl::enums::{ButtonType, InlineButtonType as T, KeyboardButton, KeyboardButtonRow, KeyboardInlineButton, KeyboardInlineButtonRow, ReplyMarkup as M};
    match markup {
        M::ReplyInlineMarkup(m) => {
            let rows = m.rows.iter().map(|row| {
                let KeyboardInlineButtonRow::Row(row) = row;
                let one = |b: &KeyboardInlineButton| {
                    let KeyboardInlineButton::Button(b) = b;
                    let press = match &b.r#type {
                        T::Url(u) => Press::Url(u.url.clone()),
                        T::Callback(c) if !c.requires_password => Press::Data(c.data.clone()),
                        T::Copy(c) => Press::Copy(c.copy_text.clone()),
                        T::UserProfile(p) => Press::Chat(p.user_id),
                        _ => Press::Other,
                    };
                    Button { text: b.text.clone(), press }
                };
                row.buttons.iter().map(one).collect()
            });
            (rows.collect(), None)
        }
        M::ReplyKeyboardMarkup(m) => {
            let rows = m.rows.iter().map(|row| {
                let KeyboardButtonRow::Row(row) = row;
                // Only plain ones: the rest would send a phone number or a place.
                let text = |b: &KeyboardButton| {
                    let KeyboardButton::Button(b) = b;
                    matches!(b.r#type, ButtonType::Default).then(|| b.text.clone())
                };
                row.buttons.iter().filter_map(text).collect::<Vec<_>>()
            });
            (vec![], Some(rows.filter(|r| !r.is_empty()).collect()))
        }
        M::ReplyKeyboardHide(_) => (vec![], Some(vec![])),
        _ => (vec![], None),
    }
}

fn poll(p: Option<&tl::enums::Poll>, r: &tl::enums::PollResults, id: i64) -> (Poll, bool) {
    let tl::enums::PollResults::Results(r) = r;
    let mut out = Poll { id, question: String::new(), answers: vec![], total: r.total_voters.unwrap_or(0), closed: false, many: false, quiz: false, public: false };
    if let Some(tl::enums::Poll::Poll(p)) = p {
        (out.question, out.closed, out.many, out.quiz, out.public) = (plain(&p.question), p.closed, p.multiple_choice, p.quiz, p.public_voters);
        for a in &p.answers {
            if let tl::enums::PollAnswer::Answer(a) = a {
                out.answers.push(Answer { text: plain(&a.text), option: a.option.clone(), votes: 0, mine: false, right: false });
            }
        }
    }
    for v in r.results.iter().flatten() {
        let tl::enums::PollAnswerVoters::Voters(v) = v;
        let ix = out.answers.iter().position(|a| a.option == v.option).unwrap_or_else(|| {
            out.answers.push(Answer { text: String::new(), option: v.option.clone(), votes: 0, mine: false, right: false });
            out.answers.len() - 1
        });
        let a = &mut out.answers[ix];
        (a.votes, a.mine, a.right) = (v.voters.unwrap_or(0), v.chosen, v.correct);
    }
    (out, r.min)
}

fn map(geo: &tl::enums::GeoPoint, name: &str) -> Press {
    match geo {
        tl::enums::GeoPoint::Point(g) => {
            let name: String = name.chars().map(|c| if c.is_alphanumeric() { c } else { '+' }).collect();
            Press::Url(format!("https://maps.apple.com/?ll={0},{1}&q={2}", g.lat, g.long, if name.is_empty() { format!("{},{}", g.lat, g.long) } else { name }))
        }
        tl::enums::GeoPoint::Empty => Press::Other,
    }
}

/// What a message carries besides the text: a poll, a card, the picture of a web page.
pub fn extras(m: &tl::enums::MessageMedia) -> (Option<Poll>, Option<Card>, Option<tl::enums::Photo>) {
    use tl::enums::MessageMedia as M;
    let card = |site: &str, title: String, text: String, open| Some(Card { site: site.into(), title, text, open });
    match m {
        M::Poll(p) => {
            let tl::enums::Poll::Poll(raw) = &p.poll;
            (Some(poll(Some(&p.poll), &p.results, raw.id).0), None, None)
        }
        M::Contact(c) => {
            let open = if c.user_id != 0 { Press::Chat(c.user_id) } else { Press::Copy(c.phone_number.clone()) };
            let phone = if c.phone_number.starts_with('+') { c.phone_number.clone() } else { format!("+{}", c.phone_number) };
            (None, card("Контакт", format!("{} {}", c.first_name, c.last_name).trim().into(), phone, open), None)
        }
        M::Geo(g) => (None, card("Место", "Открыть на карте".into(), String::new(), map(&g.geo, "")), None),
        M::GeoLive(g) => (None, card("Трансляция места", "Открыть на карте".into(), String::new(), map(&g.geo, "")), None),
        M::Venue(v) => (None, card("Место", v.title.clone(), v.address.clone(), map(&v.geo, &v.title)), None),
        M::WebPage(w) => match &w.webpage {
            tl::enums::WebPage::Page(p) => {
                let mut text = p.description.clone().unwrap_or_default();
                if let Some((n, _)) = text.char_indices().nth(280) {
                    text.truncate(n);
                    text.push('…');
                }
                let title = p.title.clone().or_else(|| p.author.clone()).unwrap_or_default();
                let site = p.site_name.clone().unwrap_or_else(|| p.display_url.clone());
                (None, card(&site, title, text, Press::Url(p.url.clone())), p.photo.clone())
            }
            _ => (None, None, None),
        },
        _ => (None, None, None),
    }
}

fn doing(a: &tl::enums::SendMessageAction) -> Option<&'static str> {
    use tl::enums::SendMessageAction as A;
    Some(match a {
        A::SendMessageTypingAction => "печатает",
        A::SendMessageRecordAudioAction | A::SendMessageUploadAudioAction(_) => "записывает голосовое",
        A::SendMessageRecordRoundAction | A::SendMessageUploadRoundAction(_) => "записывает кружок",
        A::SendMessageRecordVideoAction | A::SendMessageUploadVideoAction(_) => "отправляет видео",
        A::SendMessageUploadPhotoAction(_) => "отправляет фото",
        A::SendMessageUploadDocumentAction(_) => "отправляет файл",
        A::SendMessageChooseStickerAction => "выбирает стикер",
        A::SendMessageCancelAction => "",
        _ => return None,
    })
}

fn inside(u: &tl::enums::Updates) -> &[tl::enums::Update] {
    match u {
        tl::enums::Updates::Updates(u) => &u.updates,
        tl::enums::Updates::Combined(u) => &u.updates,
        _ => &[],
    }
}

fn dialog_of(p: tl::enums::DialogPeer) -> Option<i64> {
    match p {
        tl::enums::DialogPeer::Peer(p) => Some(dialog_id(p.peer)),
        _ => None,
    }
}

/// Everything an iterator of messages gives, ready for the window.
macro_rules! read {
    ($net:expr, $iter:expr) => {
        async {
            let mut iter = $iter;
            let mut messages: Vec<Msg> = Vec::new();
            while let Some(m) = iter.next().await? {
                messages.push($net.message(&m));
            }
            $net.customs(messages.iter_mut().map(|m| &mut m.reactions)).await;
            Res::Ok(messages)
        }
    };
}

impl Net {
    /// Updates that the library passes on as they are.
    pub(super) async fn noticed(&self, update: tl::enums::Update) {
        use tl::enums::Update as U;
        let typing = |chat: i64, from: i64, action: &tl::enums::SendMessageAction| {
            if let Some(what) = doing(action) {
                let who = self.known.lock().unwrap().firsts.get(&from).cloned().unwrap_or_default();
                self.send(Event::Typing { chat, who, what });
            }
        };
        match update {
            U::UserTyping(u) => typing(u.user_id, u.user_id, &u.action),
            U::ChatUserTyping(u) => typing(-u.chat_id, dialog_id(u.from_id), &u.action),
            U::ChannelUserTyping(u) => typing(channel_id(u.channel_id), dialog_id(u.from_id), &u.action),
            U::UserStatus(u) => self.send(Event::Seen { user: u.user_id, seen: seen(&u.status) }),
            U::DraftMessage(u) if u.top_msg_id.is_none() => self.send(Event::Draft { chat: dialog_id(u.peer), text: draft(&u.draft) }),
            U::DialogPinned(u) => {
                if let Some(chat) = dialog_of(u.peer) {
                    self.send(Event::Pinned { chat, on: u.pinned });
                }
            }
            U::DialogUnreadMark(u) => {
                if let Some(chat) = dialog_of(u.peer) {
                    self.send(Event::Marked { chat, on: u.unread });
                }
            }
            U::PinnedMessages(u) => self.send(Event::Repinned(dialog_id(u.peer))),
            U::PinnedChannelMessages(u) => self.send(Event::Repinned(channel_id(u.channel_id))),
            U::MessagePoll(u) => {
                let (poll, min) = poll(u.poll.as_ref(), &u.results, u.poll_id);
                self.send(Event::Poll { poll, min });
            }
            other => self.reacted(&other).await,
        }
    }

    /// Messages with the words in all chats that the window knows.
    pub(super) async fn everywhere(&self, query: &str) -> Vec<(i64, Msg)> {
        let mut iter = self.client.search_all_messages().query(query).limit(30);
        let mut found = Vec::new();
        while let Ok(Some(m)) = iter.next().await {
            found.push((m.peer_id().bot_api_dialog_id_unchecked(), self.message(&m)));
        }
        found
    }

    async fn known_chat(&self, peer: &Peer) -> Res<Chat> {
        let reference = peer.to_ref().await?.ok_or("чат не найден")?;
        Ok(self.chat(peer, reference).await)
    }

    async fn profile(&self, chat: i64, all: bool) -> Res<Profile> {
        let peer = self.peer(chat).ok_or("чат не найден")?;
        let mut p = Profile { chat, ..Default::default() };
        if chat > 0 {
            let tl::enums::users::UserFull::Full(full) = self.client.invoke(&f::users::GetFullUser { id: peer.into() }).await?;
            let tl::enums::UserFull::Full(u) = full.full_user;
            (p.about, p.blocked) = (u.about.unwrap_or_default(), u.blocked);
            if let Some(tl::enums::Birthday::Birthday(b)) = u.birthday {
                p.birthday = match b.year {
                    Some(y) => format!("{:02}.{:02}.{y}", b.day, b.month),
                    None => format!("{:02}.{:02}", b.day, b.month),
                };
            }
            for user in full.users {
                if let tl::enums::User::User(u) = user
                    && u.id == chat
                {
                    p.phone = u.phone.map(|n| format!("+{n}")).unwrap_or_default();
                    p.username = u.username.unwrap_or_default();
                    if let Some(s) = &u.status {
                        self.send(Event::Seen { user: chat, seen: seen(s) });
                    }
                }
            }
            return Ok(p);
        }
        let full = if own_numbers(chat) {
            self.client.invoke(&f::channels::GetFullChannel { channel: peer.into() }).await?
        } else {
            self.client.invoke(&f::messages::GetFullChat { chat_id: -chat }).await?
        };
        let tl::enums::messages::ChatFull::Full(full) = full;
        match full.full_chat {
            tl::enums::ChatFull::Full(c) => {
                p.about = c.about;
                if let tl::enums::ChatParticipants::Participants(all) = c.participants {
                    p.count = Some(all.participants.len() as i32);
                }
            }
            tl::enums::ChatFull::ChannelFull(c) => (p.about, p.count, p.online) = (c.about, c.participants_count, c.online_count),
            _ => {}
        }
        if !all {
            return Ok(p);
        }
        self.send(Event::Profile(p.clone())); // the list of members takes longer
        let mut iter = self.client.iter_participants(peer);
        while p.people.len() < 200 {
            // Channels show the list only to their owners. That is not a mistake.
            let Ok(Some(who)) = iter.next().await else { break };
            use grammers_client::peer::Role;
            let role = match who.role {
                Role::Creator(_) => "владелец",
                Role::Admin(_) => "админ",
                Role::Banned(_) | Role::Left(_) => continue,
                _ => "",
            };
            let id = who.user.id().bot_api_dialog_id_unchecked();
            if let Ok(Some(reference)) = who.user.to_ref().await {
                self.known.lock().unwrap().refs.entry(id).or_insert(reference);
            }
            self.face(id, &Peer::User(who.user.clone()));
            p.people.push(Person { id, name: who.user.full_name(), role: role.into(), seen: seen(who.user.status()) });
        }
        if p.count.is_none() {
            p.count = Some(p.people.len() as i32);
        }
        let rank = |p: &Person| match p.role.as_str() {
            "владелец" => 0,
            "админ" => 1,
            _ => 2,
        };
        p.people.sort_by_key(|p| (rank(p), !matches!(p.seen, Seen::Online(_)), p.name.clone()));
        Ok(p)
    }

    async fn change(&self, chat: i64, what: Change) -> Res<()> {
        let peer = self.peer(chat).ok_or("чат не найден")?;
        let dialog = || tl::types::InputDialogPeer { peer: peer.into() }.into();
        match what {
            Change::Pin(on) => {
                self.client.invoke(&f::messages::ToggleDialogPin { pinned: on, peer: dialog() }).await?;
                self.send(Event::Pinned { chat, on });
            }
            Change::Unread(on) => {
                self.client.invoke(&f::messages::MarkDialogUnread { unread: on, parent_peer: None, peer: dialog() }).await?;
                self.send(Event::Marked { chat, on });
            }
            Change::Mute(on) => {
                let settings = tl::types::InputPeerNotifySettings {
                    show_previews: None,
                    silent: None,
                    mute_until: Some(if on { FOREVER } else { 0 }),
                    sound: None,
                    stories_muted: None,
                    stories_hide_sender: None,
                    stories_sound: None,
                };
                let to = tl::types::InputNotifyPeer { peer: peer.into() }.into();
                self.client.invoke(&f::account::UpdateNotifySettings { peer: to, settings: settings.into() }).await?;
                self.send(Event::Muted { chat, muted: on });
            }
            Change::Archive(on) => {
                let one = tl::types::InputFolderPeer { peer: peer.into(), folder_id: on as i32 }.into();
                self.client.invoke(&f::folders::EditPeerFolders { folder_peers: vec![one] }).await?;
                self.send(Event::Archived { chat, archived: on });
            }
            Change::Block(true) => drop(self.client.invoke(&f::contacts::Block { my_stories_from: false, id: peer.into() }).await?),
            Change::Block(false) => drop(self.client.invoke(&f::contacts::Unblock { my_stories_from: false, id: peer.into() }).await?),
            Change::Leave => {
                if own_numbers(chat) {
                    self.client.delete_dialog(peer).await?;
                } else {
                    if chat < 0 {
                        // Already being out of the group is not a reason to keep it in the list.
                        let request = f::messages::DeleteChatUser { revoke_history: false, chat_id: -chat, user_id: tl::enums::InputUser::UserSelf };
                        if let Err(e) = self.client.invoke(&request).await
                            && !e.to_string().contains("USER_NOT_PARTICIPANT")
                        {
                            return Err(e.into());
                        }
                    }
                    // Only on this side. A long history goes away in several steps.
                    let request = f::messages::DeleteHistory { just_clear: false, revoke: false, peer: peer.into(), max_id: 0, min_date: None, max_date: None };
                    loop {
                        let tl::enums::messages::AffectedHistory::History(done) = self.client.invoke(&request).await?;
                        if done.offset <= 0 {
                            break;
                        }
                    }
                }
                self.send(Event::Left(chat));
            }
        }
        if let Change::Block(_) = what {
            self.send(Event::Profile(self.profile(chat, true).await?));
        }
        Ok(())
    }

    async fn save_folder(&self, folder: Folder) -> Res<()> {
        use tl::enums::DialogFilter as D;
        let tl::enums::messages::DialogFilters::Filters(all) = self.client.invoke(&f::messages::GetDialogFilters {}).await?;
        let title = |old: Option<&tl::enums::TextWithEntities>| match old {
            Some(t) if plain(t) == folder.name => t.clone(), // it may have its own emoji inside
            _ => tl::types::TextWithEntities { text: folder.name.clone(), entities: vec![] }.into(),
        };
        let input = |ids: &[i64]| -> Vec<tl::enums::InputPeer> {
            let one = |id: &i64| if *id == 0 { Some(tl::enums::InputPeer::PeerSelf) } else { self.peer(*id).map(Into::into) };
            ids.iter().filter_map(one).collect()
        };
        // What this window cannot change must stay as it was in the other apps.
        let old = all.filters.iter().find(|x| match x {
            D::Filter(x) => x.id == folder.id,
            D::Chatlist(x) => x.id == folder.id,
            D::Default => false,
        });
        let lost = "в папке есть чаты, которых Strizh не видит. Измени её в обычном Telegram";
        let whole = |ids: &[i64], peers: &[tl::enums::InputPeer]| ids.len() == peers.len();
        let (pinned, include) = (input(&folder.pinned), input(&folder.include));
        if !whole(&folder.pinned, &pinned) || !whole(&folder.include, &include) {
            return Err(lost.into());
        }
        let (id, filter) = match old {
            Some(D::Chatlist(x)) => {
                let mut x = x.clone();
                (x.title, x.pinned_peers, x.include_peers) = (title(Some(&x.title)), pinned, include);
                (x.id, D::Chatlist(x))
            }
            Some(D::Filter(x)) => {
                let mut x = x.clone();
                (x.title, x.pinned_peers, x.include_peers) = (title(Some(&x.title)), pinned, include);
                (x.contacts, x.non_contacts, x.groups, x.broadcasts, x.bots) =
                    (folder.contacts, folder.strangers, folder.groups, folder.channels, folder.bots);
                (x.id, D::Filter(x))
            }
            _ => {
                let taken = |id: i32| all.filters.iter().any(|x| matches!(x, D::Filter(x) if x.id == id) || matches!(x, D::Chatlist(x) if x.id == id));
                let id = (2..=255).find(|id| !taken(*id)).ok_or("папок уже слишком много")?;
                let new = tl::types::DialogFilter {
                    contacts: folder.contacts,
                    non_contacts: folder.strangers,
                    groups: folder.groups,
                    broadcasts: folder.channels,
                    bots: folder.bots,
                    exclude_muted: false,
                    exclude_read: false,
                    exclude_archived: true,
                    title_noanimate: false,
                    id,
                    title: title(None),
                    emoticon: None,
                    color: None,
                    pinned_peers: pinned,
                    include_peers: include,
                    exclude_peers: vec![],
                };
                (id, D::Filter(new))
            }
        };
        self.client.invoke(&f::messages::UpdateDialogFilter { id, filter: Some(filter) }).await?;
        self.folders().await;
        Ok(())
    }

    async fn stories(&self) -> Res<()> {
        let request = f::stories::GetAllStories { next: false, hidden: false, state: None };
        let tl::enums::stories::AllStories::Stories(all) = self.client.invoke(&request).await? else { return Ok(()) };
        for u in &all.users {
            if let tl::enums::User::User(u) = u
                && let Some(auth) = u.access_hash
                && let Some(id) = PeerId::from_bot_api_dialog_id(u.id)
            {
                self.known.lock().unwrap().refs.entry(u.id).or_insert(PeerRef { id, auth: PeerAuth::from_hash(auth) });
            }
        }
        let users = all.users.iter().map(|u| Peer::User(grammers_client::peer::User::from_raw(&self.client, u.clone())));
        for peer in users.chain(all.chats.iter().map(|c| Peer::from_raw(&self.client, c.clone()))) {
            self.face(peer.id().bot_api_dialog_id_unchecked(), &peer);
        }
        let names: HashMap<i64, String> = all
            .users
            .iter()
            .filter_map(|u| match u {
                tl::enums::User::User(u) => Some((u.id, u.first_name.clone().unwrap_or_default())),
                _ => None,
            })
            .chain(all.chats.iter().filter_map(|c| match c {
                tl::enums::Chat::Channel(c) => Some((channel_id(c.id), c.title.clone())),
                _ => None,
            }))
            .collect();
        let mut out = Vec::new();
        for one in all.peer_stories {
            let tl::enums::PeerStories::Stories(one) = one;
            let chat = dialog_id(one.peer);
            let items: Vec<_> = one.stories.into_iter().filter_map(|s| self.story(s)).collect();
            if !items.is_empty() {
                out.push(Stories { chat, name: names.get(&chat).cloned().unwrap_or_default(), items, read: one.max_read_id.unwrap_or(0) });
            }
        }
        self.send(Event::Stories(out));
        Ok(())
    }

    fn story(&self, s: tl::enums::StoryItem) -> Option<Msg> {
        let tl::enums::StoryItem::Item(s) = s else { return None };
        let mut m = crate::demo::message(s.id, false, s.caption.as_deref().unwrap_or(""), s.date as i64);
        match Media::from_raw(s.media)? {
            Media::Photo(p) => {
                let (size, w, h) = best_size(&p.thumbs())?;
                self.known.lock().unwrap().photos.insert(p.id(), size);
                m.photo = Some(Photo { id: p.id(), w, h });
            }
            Media::Document(d) => m.file = self.file(&d),
            _ => return None,
        }
        Some(m)
    }

    pub(super) async fn more(&self, cmd: Cmd) -> Res<()> {
        let find = |chat: i64| self.peer(chat).ok_or("чат не найден");
        match cmd {
            Cmd::Newer(chat, after) => {
                let messages = match read!(self, self.client.iter_messages(find(chat)?).limit(PAGE).offset_id(after).reverse(true)).await {
                    Ok(m) => m,
                    Err(e) => {
                        self.send(Event::HistoryFailed(chat));
                        return Err(e);
                    }
                };
                let end = messages.len() < PAGE;
                self.send(Event::Newer { chat, messages: messages.clone(), end });
                self.authors(chat, messages).await;
            }
            Cmd::Around(chat, id) => {
                let peer = find(chat)?;
                let (back, on) = (
                    self.client.iter_messages(peer).limit(PAGE / 2).offset_id(id + 1),
                    self.client.iter_messages(peer).limit(PAGE / 2).offset_id(id).reverse(true),
                );
                let (old, new) = tokio::join!(read!(self, back), read!(self, on));
                let found = match (old, new) {
                    (Ok(old), Ok(new)) if old.first().is_some_and(|m| m.id == id) => Ok((old, new)),
                    (Ok(_), Ok(_)) => Err("Это сообщение удалено".into()),
                    (Err(e), _) | (_, Err(e)) => Err(e),
                };
                let (mut messages, new) = match found {
                    Ok(both) => both,
                    Err(e) => {
                        self.send(Event::HistoryFailed(chat));
                        return Err(e);
                    }
                };
                let (start, end) = (messages.len() < PAGE / 2, new.len() < PAGE / 2);
                messages.reverse();
                messages.extend(new);
                self.send(Event::Around { chat, id, messages: messages.clone(), start, end });
                self.authors(chat, messages).await;
            }
            Cmd::Profile(chat, all) => self.send(Event::Profile(self.profile(chat, all).await?)),
            Cmd::Shared { chat, kind, before } => {
                use tl::enums::MessagesFilter as M;
                let filter = match kind {
                    Shared::Media => M::InputMessagesFilterPhotoVideo,
                    Shared::Files => M::InputMessagesFilterDocument,
                    Shared::Links => M::InputMessagesFilterUrl,
                    Shared::Music => M::InputMessagesFilterMusic,
                    Shared::Voices => M::InputMessagesFilterRoundVoice,
                };
                let messages = read!(self, self.client.search_messages(find(chat)?).filter(filter).offset_id(before).limit(PAGE)).await?;
                let end = messages.len() < PAGE;
                self.send(Event::Shared { chat, kind, messages, more: before != 0, end });
            }
            Cmd::Find { chat, text } => {
                let messages = read!(self, self.client.search_messages(find(chat)?).query(&text).limit(100)).await?;
                self.send(Event::Hits { chat, text, messages });
            }
            Cmd::Pins(chat) => {
                let filter = tl::enums::MessagesFilter::InputMessagesFilterPinned;
                let messages = read!(self, self.client.search_messages(find(chat)?).filter(filter).limit(30)).await?;
                self.send(Event::Pins { chat, messages });
            }
            Cmd::Pin { chat, id, on } => {
                let request = f::messages::UpdatePinnedMessage { silent: true, unpin: !on, pm_oneside: false, peer: find(chat)?.into(), id };
                self.client.invoke(&request).await?;
                self.send(Event::Repinned(chat));
            }
            // These two are only a courtesy: nobody has to hear that they failed.
            Cmd::Typing(chat) => {
                let action = tl::enums::SendMessageAction::SendMessageTypingAction;
                let _ = self.client.invoke(&f::messages::SetTyping { peer: find(chat)?.into(), top_msg_id: None, action }).await;
            }
            Cmd::Here(here) => {
                let _ = self.client.invoke(&f::account::UpdateStatus { offline: !here }).await;
            }
            Cmd::Change(chat, what) => self.change(chat, what).await?,
            Cmd::Draft { chat, text } => {
                let request = f::messages::SaveDraft {
                    no_webpage: false,
                    invert_media: false,
                    reply_to: None,
                    peer: find(chat)?.into(),
                    message: text,
                    entities: None,
                    media: None,
                    effect: None,
                    suggested_post: None,
                    rich_message: None,
                };
                self.client.invoke(&request).await?;
            }
            Cmd::Folder(folder) => self.save_folder(folder).await?,
            Cmd::DropFolder(id) => {
                self.client.invoke(&f::messages::UpdateDialogFilter { id, filter: None }).await?;
                self.folders().await;
            }
            Cmd::Press { chat, id, data } => {
                let request = f::messages::GetBotCallbackAnswer { game: false, peer: find(chat)?.into(), msg_id: id, data: Some(data), password: None };
                let tl::enums::messages::BotCallbackAnswer::Answer(a) = self.client.invoke(&request).await?;
                self.send(Event::Answer { text: a.message.unwrap_or_default(), url: a.url });
            }
            Cmd::Vote { chat, id, options } => {
                let updates = self.client.invoke(&f::messages::SendVote { peer: find(chat)?.into(), msg_id: id, options }).await?;
                for u in inside(&updates) {
                    if matches!(u, tl::enums::Update::MessagePoll(_)) {
                        self.noticed(u.clone()).await;
                    }
                }
            }
            Cmd::Go(name, id) => {
                let peer = self.client.resolve_username(&name).await?.ok_or("Такого имени в Telegram нет")?;
                self.send(Event::Go(self.known_chat(&peer).await?, id));
            }
            Cmd::Join(chat) => {
                if let Some(peer) = self.client.join_chat(find(chat)?).await? {
                    self.send(Event::Go(self.known_chat(&peer).await?, None));
                }
            }
            Cmd::Group { title, people } => {
                let users = people.iter().filter_map(|id| self.peer(*id)).map(Into::into).collect();
                let tl::enums::messages::InvitedUsers::Users(done) = self.client.invoke(&f::messages::CreateChat { users, title, ttl_period: None }).await?;
                let chats = match done.updates {
                    tl::enums::Updates::Updates(u) => u.chats,
                    tl::enums::Updates::Combined(u) => u.chats,
                    _ => vec![],
                };
                if let Some(c) = chats.into_iter().next() {
                    self.send(Event::Go(self.known_chat(&Peer::from_raw(&self.client, c)).await?, None));
                }
                if !done.missing_invitees.is_empty() {
                    return Err("Группа создана, но не всех удалось добавить: так у них настроена приватность".into());
                }
            }
            Cmd::Stories => self.stories().await?,
            Cmd::StorySeen { chat, id } => {
                self.client.invoke(&f::stories::ReadStories { peer: find(chat)?.into(), max_id: id }).await?;
            }
            _ => {}
        }
        Ok(())
    }
}
