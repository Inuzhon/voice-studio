use super::Layout;

pub(super) const LAYOUT: Layout = Layout {
    root: "Game",
    instructions: "Для отдельной копии игры\nПапка Game содержит только заменённый архив. Внеси его с сохранением пути в отдельную полную копию той же сборки. Не меняй оригинал. Ravana — выбери копию через --game-dir. LARP — через LARP_GAME_DIR. ReVIctory — через [paths].game_dir. Для отката верни прежний путь. Это не мод DLL/ASI.",
};
