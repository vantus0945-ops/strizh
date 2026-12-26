<img src="assets/icon.png" width="96" alt="">

# Strizh

A small, fast chat client for the Telegram network. macOS, written from scratch in Rust. *Strizh* is Russian for "swift", the bird.

[По-русски](#по-русски)

![Strizh with invented chats](media/strizh.gif)

*All chats in the picture are invented.*

| MacBook Air, 1000 invented chats | |
|---|---|
| First picture after launch | 0.14 s (0.8 s the very first time) |
| Memory | 47–66 MB |
| Processor when idle | 0% |
| Size of the app | 30 MB |

With a real account of 183 chats it took 79–85 MB shortly after sign-in.

**Works:** sign-in with a code and a password, chats, conversations, sending text, photos, files, stickers, GIFs and voice messages, recording round messages, playing video, reactions, notifications, forwarding, editing and deleting messages, folders, archive, albums, replies, links, read marks, search. Chats you have already loaded are shown at launch before the network answers.

**Not there yet:** profiles, animated stickers (shown still), stories, calls, secret chats.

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
- Opening a chat marks it as read, as in any other client.
- The session, recent messages and pictures are stored in `~/Library/Application Support/Strizh`. Only your macOS user can open the folder, but it is not encrypted.

Built on [grammers](https://codeberg.org/Lonami/grammers) and [gpui](https://www.gpui.rs). License: MIT.

## По-русски

Маленький и быстрый клиент сети Telegram для мака, написан с нуля на Rust.

**Работает:** вход по коду и паролю, чаты, переписка, отправка текста, фото, файлов, стикеров, гифок и голосовых, запись кружков, просмотр видео, реакции, уведомления, пересылка, правка и удаление сообщений, папки, архив, альбомы, ответы, ссылки, галочки прочтения, поиск. Уже загруженные чаты видны сразу при запуске, до ответа сети.

**Пока нет:** профилей, анимации стикеров (видны неподвижно), сторис, звонков, секретных чатов.

Посмотреть без аккаунта, на выдуманных чатах: `cargo run --release -- --demo`. Для своего аккаунта создай приложение на [my.telegram.org](https://my.telegram.org), запиши ключи в `~/Library/Application Support/Strizh/keys.json` (образец выше) и запусти `bash tools/app.sh`.

Клиент неофициальный и к Telegram отношения не имеет. За такими клиентами Telegram присматривает, так что пользуйся на свой риск и не рассылай спам. Данные лежат на твоём маке и не зашифрованы.
