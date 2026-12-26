<img src="assets/icon.png" width="96" alt="">

# Strizh

A small, fast chat client for the Telegram network. macOS, written from scratch in Rust. *Strizh* is Russian for "swift", the bird.

[По-русски](#по-русски)

![Strizh with invented chats](media/strizh.gif)

*All chats in the picture are invented.*

| MacBook Air, 1000 invented chats | |
|---|---|
| First picture after launch | 0.14 s (0.8 s the very first time) |
| Memory | 45–66 MB |
| Processor when idle | 0% |
| Size of the app | 32 MB |

With a real account of 222 chats it takes about 70 MB shortly after launch.

**Works:** sign-in with a code and a password, chats, conversations, sending text, photos, files, stickers, GIFs and voice messages, recording round messages, playing video, reactions, notifications, forwarding, editing, deleting, pinning and selecting messages, folders and their editing, archive, albums, replies, links and previews, read marks, profiles with members and shared media, statuses and "typing", drafts, animated stickers, stories (watching), polls, bot buttons, new groups, search in one chat and in all of them. Chats you have already loaded are shown at launch before the network answers.

**Not there yet:** calls, secret chats, publishing stories, payments, games and web apps of bots. About one drawn sticker in eight uses effects that are not supported yet and stays still.

## Run

You need a Mac with Xcode and [Rust](https://rust-lang.org).

```bash
git clone https://github.com/vantus0945-ops/strizh
cd strizh
cargo run --release -- --demo
```

This opens the invented chats, no account needed. For your own account:

1. Create an app at [my.telegram.org](https://my.telegram.org).
2. Put its keys in `~/Library/Application Support/Strizh/keys.json`:
   ```json
   {"api_id": 12345, "api_hash": "your hash"}
   ```
3. Run `bash tools/app.sh` and open `build/Strizh.app`.

## Good to know

- This is an unofficial client, not affiliated with Telegram. Telegram watches accounts that use unofficial clients, so use it at your own risk and do not send spam.
- Opening a chat marks it as read, others see you online and typing, and authors see that you watched their story, as in any other client.
- The session, recent messages and pictures are stored in `~/Library/Application Support/Strizh`. Only your macOS user can open the folder, but it is not encrypted.

Built on [grammers](https://codeberg.org/Lonami/grammers) and [gpui](https://www.gpui.rs). License: MIT.

## По-русски

Маленький и быстрый клиент сети Telegram для мака, написан с нуля на Rust.

**Работает:** вход по коду и паролю, чаты, переписка, отправка текста, фото, файлов, стикеров, гифок и голосовых, запись кружков, просмотр видео, реакции, уведомления, пересылка, правка, удаление, закрепление и выбор сообщений, папки и их правка, архив, альбомы, ответы, ссылки с карточками, галочки прочтения, профили с участниками и общими медиа, статусы и «печатает», черновики, живые стикеры, просмотр историй, опросы, кнопки ботов, новые группы, поиск в одном чате и во всех сразу. Уже загруженные чаты видны сразу при запуске, до ответа сети.

**Пока нет:** звонков, секретных чатов, публикации историй, оплаты, игр и веб-приложений ботов. Примерно каждый восьмой рисованный стикер использует эффекты, которых здесь пока нет, и стоит неподвижно.

Посмотреть без аккаунта, на выдуманных чатах: `cargo run --release -- --demo`. Для своего аккаунта создай приложение на [my.telegram.org](https://my.telegram.org), запиши ключи в `~/Library/Application Support/Strizh/keys.json` (образец выше) и запусти `bash tools/app.sh`.

Клиент неофициальный и к Telegram отношения не имеет. За такими клиентами Telegram присматривает, так что пользуйся на свой риск и не рассылай спам. Данные лежат на твоём маке и не зашифрованы.
