use super::Layout;

pub(super) const LAYOUT: Layout = Layout {
    root: "mods/g",
    instructions: "VISE VFS · экспериментальная подмена g:/\nНужен подключённый vise-vfs.asi с enabled=true и allow_rpf_overrides=true. Перенеси файлы из mods в активную папку mods_dir VISE с сохранением пути g/. Не используй mods/stream. Проверь в vise.log попадание по пути архива после перезапуска. Если сборка читает файл напрямую, без g:/, используй отдельную копию игры. Для отката убери только добавленный RPF. Не заменяй существующие моды.",
};
