import { t } from "../i18n";

export const player = ["next", "previous", "pause", "play", "quieter", "louder", "mute", "unmute"] as const;
export const computer = ["pc_quieter", "pc_louder", "pc_mute", "pc_unmute"] as const;
export type Command = typeof player[number] | typeof computer[number];

export function commandNames(): Record<Command, string> {
  return {
    next: t("Следующий трек"),
    previous: t("Предыдущий трек"),
    pause: t("Пауза"),
    play: t("Продолжить воспроизведение"),
    quieter: t("Музыка тише"),
    louder: t("Музыка громче"),
    mute: t("Выключить звук музыки"),
    unmute: t("Включить звук музыки"),
    pc_quieter: t("Звук компьютера тише"),
    pc_louder: t("Звук компьютера громче"),
    pc_mute: t("Выключить звук компьютера"),
    pc_unmute: t("Включить звук компьютера"),
  };
}

export function commandName(id: string): string | undefined {
  if (id === "level") return t("Установить громкость музыки");
  const names = commandNames();
  return Object.prototype.hasOwnProperty.call(names, id) ? names[id as Command] : undefined;
}
