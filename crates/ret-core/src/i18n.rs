use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Language {
    En,
    Ja,
    ZhHans,
    ZhHant,
    Ko,
    De,
    Fr,
    Es,
    It,
    PtBr,
    PtPt,
    Ru,
    Pl,
    Nl,
    Sv,
    Tr,
    Ar,
    Th,
    Vi,
    Id,
    Uk,
    Cs,
    Hu,
    Ro,
    El,
    He,
    Nb,
    Da,
    Fi,
    Hi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Strings {
    pub end_task: &'static str,
    pub tray_tooltip: &'static str,
    pub tray_pause: &'static str,
    pub tray_resume: &'static str,
    pub tray_autostart: &'static str,
    pub tray_exit: &'static str,
    pub status_running: &'static str,
    pub status_paused: &'static str,
    pub install_done: &'static str,
}

struct LocaleEntry {
    lang: Language,
    tag: &'static str,
    primary_lang_id: u16,
    strings: Strings,
}

const LOCALES: &[LocaleEntry] = &[
    LocaleEntry {
        lang: Language::En,
        tag: "en",
        primary_lang_id: 0x09,
        strings: Strings {
            end_task: "End task",
            tray_tooltip: "RustEndTask (Taskbar End Task)",
            tray_pause: "Pause",
            tray_resume: "Resume",
            tray_autostart: "Run at Windows startup",
            tray_exit: "Exit",
            status_running: "Running",
            status_paused: "Paused",
            install_done: "RustEndTask is installed and running.",
        },
    },
    LocaleEntry {
        lang: Language::Ja,
        tag: "ja",
        primary_lang_id: 0x11,
        strings: Strings {
            end_task: "タスクを終了",
            tray_tooltip: "RustEndTask (タスクバー右クリックでタスクを終了)",
            tray_pause: "一時停止",
            tray_resume: "再開",
            tray_autostart: "Windows 起動時に自動実行",
            tray_exit: "終了",
            status_running: "稼働中",
            status_paused: "一時停止中",
            install_done: "RustEndTask のインストールと起動が完了しました。",
        },
    },
    LocaleEntry {
        lang: Language::ZhHans,
        tag: "zh-Hans",
        primary_lang_id: 0x04,
        strings: Strings {
            end_task: "结束任务",
            tray_tooltip: "RustEndTask (任务栏右键结束任务)",
            tray_pause: "暂停",
            tray_resume: "恢复",
            tray_autostart: "开机自动启动",
            tray_exit: "退出",
            status_running: "运行中",
            status_paused: "已暂停",
            install_done: "RustEndTask 已安装并运行。",
        },
    },
    LocaleEntry {
        lang: Language::ZhHant,
        tag: "zh-Hant",
        primary_lang_id: 0x04,
        strings: Strings {
            end_task: "結束工作",
            tray_tooltip: "RustEndTask (工作列右鍵結束工作)",
            tray_pause: "暫停",
            tray_resume: "繼續",
            tray_autostart: "開機時自動啟動",
            tray_exit: "結束",
            status_running: "執行中",
            status_paused: "已暫停",
            install_done: "RustEndTask 已安裝並正在執行。",
        },
    },
    LocaleEntry {
        lang: Language::Ko,
        tag: "ko",
        primary_lang_id: 0x12,
        strings: Strings {
            end_task: "작업 끝내기",
            tray_tooltip: "RustEndTask (작업 표시줄 작업 끝내기)",
            tray_pause: "일시 중지",
            tray_resume: "다시 시작",
            tray_autostart: "Windows 시작 시 실행",
            tray_exit: "종료",
            status_running: "실행 중",
            status_paused: "일시 중지됨",
            install_done: "RustEndTask가 설치되어 실행 중입니다.",
        },
    },
    LocaleEntry {
        lang: Language::De,
        tag: "de",
        primary_lang_id: 0x07,
        strings: Strings {
            end_task: "Task beenden",
            tray_tooltip: "RustEndTask (Taskleiste Task beenden)",
            tray_pause: "Pausieren",
            tray_resume: "Fortsetzen",
            tray_autostart: "Bei Windows-Start ausführen",
            tray_exit: "Beenden",
            status_running: "Aktiv",
            status_paused: "Pausiert",
            install_done: "RustEndTask wurde installiert und gestartet.",
        },
    },
    LocaleEntry {
        lang: Language::Fr,
        tag: "fr",
        primary_lang_id: 0x0C,
        strings: Strings {
            end_task: "Fin de tâche",
            tray_tooltip: "RustEndTask (Fin de tâche barre des tâches)",
            tray_pause: "Suspendre",
            tray_resume: "Reprendre",
            tray_autostart: "Lancer au démarrage de Windows",
            tray_exit: "Quitter",
            status_running: "Actif",
            status_paused: "En pause",
            install_done: "RustEndTask est installé et actif.",
        },
    },
    LocaleEntry {
        lang: Language::Es,
        tag: "es",
        primary_lang_id: 0x0A,
        strings: Strings {
            end_task: "Finalizar tarea",
            tray_tooltip: "RustEndTask (Finalizar tarea en la barra)",
            tray_pause: "Pausar",
            tray_resume: "Reanudar",
            tray_autostart: "Ejecutar al iniciar Windows",
            tray_exit: "Salir",
            status_running: "En ejecución",
            status_paused: "En pausa",
            install_done: "RustEndTask está instalado y en ejecución.",
        },
    },
    LocaleEntry {
        lang: Language::It,
        tag: "it",
        primary_lang_id: 0x10,
        strings: Strings {
            end_task: "Termina attività",
            tray_tooltip: "RustEndTask (Termina attività barra applicazioni)",
            tray_pause: "Sospendi",
            tray_resume: "Riprendi",
            tray_autostart: "Avvia con Windows",
            tray_exit: "Esci",
            status_running: "In esecuzione",
            status_paused: "In pausa",
            install_done: "RustEndTask è installato e attivo.",
        },
    },
    LocaleEntry {
        lang: Language::PtBr,
        tag: "pt-BR",
        primary_lang_id: 0x16,
        strings: Strings {
            end_task: "Finalizar tarefa",
            tray_tooltip: "RustEndTask (Finalizar tarefa na barra)",
            tray_pause: "Pausar",
            tray_resume: "Retomar",
            tray_autostart: "Iniciar com o Windows",
            tray_exit: "Sair",
            status_running: "Em execução",
            status_paused: "Pausado",
            install_done: "RustEndTask foi instalado e iniciado.",
        },
    },
    LocaleEntry {
        lang: Language::PtPt,
        tag: "pt-PT",
        primary_lang_id: 0x16,
        strings: Strings {
            end_task: "Terminar tarefa",
            tray_tooltip: "RustEndTask (Terminar tarefa na barra)",
            tray_pause: "Pausar",
            tray_resume: "Retomar",
            tray_autostart: "Iniciar com o Windows",
            tray_exit: "Sair",
            status_running: "Em execução",
            status_paused: "Em pausa",
            install_done: "RustEndTask foi instalado e iniciado.",
        },
    },
    LocaleEntry {
        lang: Language::Ru,
        tag: "ru",
        primary_lang_id: 0x19,
        strings: Strings {
            end_task: "Завершить задачу",
            tray_tooltip: "RustEndTask (Завершение задачи с панели)",
            tray_pause: "Приостановить",
            tray_resume: "Возобновить",
            tray_autostart: "Запускать при входе в Windows",
            tray_exit: "Выход",
            status_running: "Работает",
            status_paused: "Пауза",
            install_done: "RustEndTask установлен и запущен.",
        },
    },
    LocaleEntry {
        lang: Language::Pl,
        tag: "pl",
        primary_lang_id: 0x15,
        strings: Strings {
            end_task: "Zakończ zadanie",
            tray_tooltip: "RustEndTask (Zakończ zadanie z paska)",
            tray_pause: "Wstrzymaj",
            tray_resume: "Wznów",
            tray_autostart: "Uruchamiaj z systemem Windows",
            tray_exit: "Zakończ",
            status_running: "Działa",
            status_paused: "Wstrzymano",
            install_done: "RustEndTask został zainstalowany i uruchomiony.",
        },
    },
    LocaleEntry {
        lang: Language::Nl,
        tag: "nl",
        primary_lang_id: 0x13,
        strings: Strings {
            end_task: "Taak beëindigen",
            tray_tooltip: "RustEndTask (Taak beëindigen vanaf taakbalk)",
            tray_pause: "Pauzeren",
            tray_resume: "Hervatten",
            tray_autostart: "Starten met Windows",
            tray_exit: "Afsluiten",
            status_running: "Actief",
            status_paused: "Gepauzeerd",
            install_done: "RustEndTask is geïnstalleerd en actief.",
        },
    },
    LocaleEntry {
        lang: Language::Sv,
        tag: "sv",
        primary_lang_id: 0x1D,
        strings: Strings {
            end_task: "Avsluta aktivitet",
            tray_tooltip: "RustEndTask (Avsluta aktivitet i aktivitetsfältet)",
            tray_pause: "Pausa",
            tray_resume: "Återuppta",
            tray_autostart: "Kör vid start av Windows",
            tray_exit: "Avsluta",
            status_running: "Körs",
            status_paused: "Pausad",
            install_done: "RustEndTask är installerat och körs.",
        },
    },
    LocaleEntry {
        lang: Language::Tr,
        tag: "tr",
        primary_lang_id: 0x1F,
        strings: Strings {
            end_task: "Görevi sonlandır",
            tray_tooltip: "RustEndTask (Görev çubuğundan görevi sonlandır)",
            tray_pause: "Duraklat",
            tray_resume: "Sürdür",
            tray_autostart: "Windows başlangıcında çalıştır",
            tray_exit: "Çıkış",
            status_running: "Çalışıyor",
            status_paused: "Duraklatıldı",
            install_done: "RustEndTask kuruldu ve çalışıyor.",
        },
    },
    LocaleEntry {
        lang: Language::Ar,
        tag: "ar",
        primary_lang_id: 0x01,
        strings: Strings {
            end_task: "إنهاء المهمة",
            tray_tooltip: "RustEndTask (إنهاء المهمة من شريط المهام)",
            tray_pause: "إيقاف مؤقت",
            tray_resume: "استئناف",
            tray_autostart: "التشغيل عند بدء Windows",
            tray_exit: "خروج",
            status_running: "قيد التشغيل",
            status_paused: "متوقف مؤقتاً",
            install_done: "تم تثبيت RustEndTask وتشغيله.",
        },
    },
    LocaleEntry {
        lang: Language::Th,
        tag: "th",
        primary_lang_id: 0x1E,
        strings: Strings {
            end_task: "จบการทำงาน",
            tray_tooltip: "RustEndTask (จบการทำงานจากทาสก์บาร์)",
            tray_pause: "หยุดชั่วคราว",
            tray_resume: "ทำต่อ",
            tray_autostart: "เริ่มทำงานพร้อม Windows",
            tray_exit: "ออก",
            status_running: "กำลังทำงาน",
            status_paused: "หยุดชั่วคราว",
            install_done: "ติดตั้งและเริ่มใช้งาน RustEndTask แล้ว",
        },
    },
    LocaleEntry {
        lang: Language::Vi,
        tag: "vi",
        primary_lang_id: 0x2A,
        strings: Strings {
            end_task: "Kết thúc tác vụ",
            tray_tooltip: "RustEndTask (Kết thúc tác vụ trên thanh tác vụ)",
            tray_pause: "Tạm dừng",
            tray_resume: "Tiếp tục",
            tray_autostart: "Chạy khi khởi động Windows",
            tray_exit: "Thoát",
            status_running: "Đang chạy",
            status_paused: "Đã tạm dừng",
            install_done: "RustEndTask đã được cài đặt và đang chạy.",
        },
    },
    LocaleEntry {
        lang: Language::Id,
        tag: "id",
        primary_lang_id: 0x21,
        strings: Strings {
            end_task: "Akhiri tugas",
            tray_tooltip: "RustEndTask (Akhiri tugas dari bilah tugas)",
            tray_pause: "Jeda",
            tray_resume: "Lanjutkan",
            tray_autostart: "Jalankan saat Windows mulai",
            tray_exit: "Keluar",
            status_running: "Berjalan",
            status_paused: "Dijeda",
            install_done: "RustEndTask terpasang dan berjalan.",
        },
    },
    LocaleEntry {
        lang: Language::Uk,
        tag: "uk",
        primary_lang_id: 0x22,
        strings: Strings {
            end_task: "Завершити завдання",
            tray_tooltip: "RustEndTask (Завершити завдання з панелі)",
            tray_pause: "Призупинити",
            tray_resume: "Відновити",
            tray_autostart: "Запускати під час запуску Windows",
            tray_exit: "Вихід",
            status_running: "Працює",
            status_paused: "Призупинено",
            install_done: "RustEndTask установлено та запущено.",
        },
    },
    LocaleEntry {
        lang: Language::Cs,
        tag: "cs",
        primary_lang_id: 0x05,
        strings: Strings {
            end_task: "Ukončit úlohu",
            tray_tooltip: "RustEndTask (Ukončit úlohu z hlavního panelu)",
            tray_pause: "Pozastavit",
            tray_resume: "Pokračovat",
            tray_autostart: "Spustit při startu Windows",
            tray_exit: "Ukončit",
            status_running: "Běží",
            status_paused: "Pozastaveno",
            install_done: "RustEndTask je nainstalován a spuštěn.",
        },
    },
    LocaleEntry {
        lang: Language::Hu,
        tag: "hu",
        primary_lang_id: 0x0E,
        strings: Strings {
            end_task: "Feladat befejezése",
            tray_tooltip: "RustEndTask (Feladat befejezése a tálcáról)",
            tray_pause: "Szüneteltetés",
            tray_resume: "Folytatás",
            tray_autostart: "Indítás a Windows rendszerrel",
            tray_exit: "Kilépés",
            status_running: "Fut",
            status_paused: "Szüneteltetve",
            install_done: "A RustEndTask telepítve lett és fut.",
        },
    },
    LocaleEntry {
        lang: Language::Ro,
        tag: "ro",
        primary_lang_id: 0x18,
        strings: Strings {
            end_task: "Terminare activitate",
            tray_tooltip: "RustEndTask (Terminare activitate din bară)",
            tray_pause: "Pauză",
            tray_resume: "Reluare",
            tray_autostart: "Pornește odată cu Windows",
            tray_exit: "Ieșire",
            status_running: "Rulează",
            status_paused: "În pauză",
            install_done: "RustEndTask este instalat și rulează.",
        },
    },
    LocaleEntry {
        lang: Language::El,
        tag: "el",
        primary_lang_id: 0x08,
        strings: Strings {
            end_task: "Τέλος εργασίας",
            tray_tooltip: "RustEndTask (Τέλος εργασίας από τη γραμμή)",
            tray_pause: "Παύση",
            tray_resume: "Συνέχιση",
            tray_autostart: "Εκκίνηση με τα Windows",
            tray_exit: "Έξοδος",
            status_running: "Εκτελείται",
            status_paused: "Σε παύση",
            install_done: "Το RustEndTask εγκαταστάθηκε και εκτελείται.",
        },
    },
    LocaleEntry {
        lang: Language::He,
        tag: "he",
        primary_lang_id: 0x0D,
        strings: Strings {
            end_task: "סיים משימה",
            tray_tooltip: "RustEndTask (סיים משימה משורת המשימות)",
            tray_pause: "השהה",
            tray_resume: "המשך",
            tray_autostart: "הפעל עם הפעלת Windows",
            tray_exit: "יציאה",
            status_running: "פועל",
            status_paused: "מושהה",
            install_done: "RustEndTask הותקן ופועל.",
        },
    },
    LocaleEntry {
        lang: Language::Nb,
        tag: "nb",
        primary_lang_id: 0x14,
        strings: Strings {
            end_task: "Avslutt oppgave",
            tray_tooltip: "RustEndTask (Avslutt oppgave fra oppgavelinjen)",
            tray_pause: "Pause",
            tray_resume: "Fortsett",
            tray_autostart: "Kjør ved oppstart av Windows",
            tray_exit: "Avslutt",
            status_running: "Kjører",
            status_paused: "Satt på pause",
            install_done: "RustEndTask er installert og kjører.",
        },
    },
    LocaleEntry {
        lang: Language::Da,
        tag: "da",
        primary_lang_id: 0x06,
        strings: Strings {
            end_task: "Afslut job",
            tray_tooltip: "RustEndTask (Afslut job fra proceslinjen)",
            tray_pause: "Pause",
            tray_resume: "Genoptag",
            tray_autostart: "Kør ved Windows-start",
            tray_exit: "Afslut",
            status_running: "Kører",
            status_paused: "Sat på pause",
            install_done: "RustEndTask er installeret og kører.",
        },
    },
    LocaleEntry {
        lang: Language::Fi,
        tag: "fi",
        primary_lang_id: 0x0B,
        strings: Strings {
            end_task: "Lopeta tehtävä",
            tray_tooltip: "RustEndTask (Lopeta tehtävä tehtäväpalkista)",
            tray_pause: "Keskeytä",
            tray_resume: "Jatka",
            tray_autostart: "Suorita Windowsin käynnistyessä",
            tray_exit: "Lopeta",
            status_running: "Käynnissä",
            status_paused: "Keskeytetty",
            install_done: "RustEndTask on asennettu ja käynnissä.",
        },
    },
    LocaleEntry {
        lang: Language::Hi,
        tag: "hi",
        primary_lang_id: 0x39,
        strings: Strings {
            end_task: "कार्य समाप्त करें",
            tray_tooltip: "RustEndTask (टास्कबार से कार्य समाप्त करें)",
            tray_pause: "रोकें",
            tray_resume: "फिर से शुरू करें",
            tray_autostart: "Windows स्टार्टअप पर चलाएँ",
            tray_exit: "बाहर निकलें",
            status_running: "चल रहा है",
            status_paused: "रुका हुआ",
            install_done: "RustEndTask इंस्टॉल हो गया है और चल रहा है।",
        },
    },
];

impl Language {
    pub fn tag(self) -> &'static str {
        self.entry().tag
    }

    pub fn strings(self) -> &'static Strings {
        &self.entry().strings
    }

    fn entry(self) -> &'static LocaleEntry {
        LOCALES
            .iter()
            .find(|e| e.lang == self)
            .unwrap_or(&LOCALES[0])
    }

    pub fn from_tag(tag: &str) -> Option<Self> {
        let normalized = tag.trim().replace('_', "-").to_ascii_lowercase();
        if normalized.is_empty() {
            return None;
        }
        let parts: Vec<&str> = normalized.split('-').filter(|p| !p.is_empty()).collect();
        let primary = *parts.first()?;

        if primary == "zh" {
            let has_hant = parts.iter().any(|p| {
                matches!(*p, "hant" | "tw" | "hk" | "mo")
            });
            return Some(if has_hant {
                Self::ZhHant
            } else {
                Self::ZhHans
            });
        }
        if primary == "pt" {
            let is_pt_portugal = parts[1..].contains(&"pt");
            return Some(if is_pt_portugal {
                Self::PtPt
            } else {
                Self::PtBr
            });
        }
        if matches!(primary, "no" | "nn" | "nb") {
            return Some(Self::Nb);
        }

        LOCALES
            .iter()
            .find(|e| e.tag.eq_ignore_ascii_case(primary))
            .map(|e| e.lang)
    }

    pub fn from_lang_id(lang_id: u16) -> Option<Self> {
        if lang_id == 0 {
            return None;
        }
        let primary = lang_id & 0x03FF;
        let sub = (lang_id >> 10) & 0x3F;
        match primary {
            0x04 => match sub {
                0x01 | 0x03 | 0x05 => Some(Self::ZhHant),
                _ => Some(Self::ZhHans),
            },
            0x16 => match sub {
                0x02 => Some(Self::PtPt),
                _ => Some(Self::PtBr),
            },
            _ => LOCALES
                .iter()
                .find(|e| e.primary_lang_id == primary)
                .map(|e| e.lang),
        }
    }
}

pub fn resolve_language(preferred_tags: &[String], default_lang_id: u16) -> Language {
    for tag in preferred_tags {
        if let Some(lang) = Language::from_tag(tag) {
            return lang;
        }
    }
    Language::from_lang_id(default_lang_id).unwrap_or(Language::En)
}

pub fn format_end_task(strings: &Strings, root_count: usize) -> String {
    if root_count > 1 {
        format!("{} ({root_count})", strings.end_task)
    } else {
        strings.end_task.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_japanese_and_chinese_variants_by_tag_and_lang_id() {
        assert_eq!(Language::from_tag("ja-JP"), Some(Language::Ja));
        assert_eq!(Language::from_tag("ja"), Some(Language::Ja));
        assert_eq!(Language::Ja.strings().end_task, "タスクを終了");

        assert_eq!(Language::from_tag("zh-CN"), Some(Language::ZhHans));
        assert_eq!(Language::from_tag("zh-Hans-SG"), Some(Language::ZhHans));
        assert_eq!(Language::ZhHans.strings().end_task, "结束任务");

        assert_eq!(Language::from_tag("zh-TW"), Some(Language::ZhHant));
        assert_eq!(Language::from_tag("zh-Hant-HK"), Some(Language::ZhHant));
        assert_eq!(Language::ZhHant.strings().end_task, "結束工作");

        assert_eq!(Language::from_tag("pt-BR"), Some(Language::PtBr));
        assert_eq!(Language::from_tag("pt-PT"), Some(Language::PtPt));

        assert_eq!(Language::from_lang_id(0x0411), Some(Language::Ja));
        assert_eq!(Language::from_lang_id(0x0409), Some(Language::En));
        assert_eq!(Language::from_lang_id(0x0804), Some(Language::ZhHans));
        assert_eq!(Language::from_lang_id(0x0404), Some(Language::ZhHant));
        assert_eq!(Language::from_lang_id(0x0412), Some(Language::Ko));
    }

    #[test]
    fn resolve_language_prefers_first_supported_tag_then_lang_id_then_en() {
        let tags = vec!["xx-YY".to_string(), "de-DE".to_string(), "en-US".to_string()];
        assert_eq!(resolve_language(&tags, 0x0411), Language::De);

        let unknown_tags = vec!["xx-YY".to_string()];
        assert_eq!(resolve_language(&unknown_tags, 0x0411), Language::Ja);
        assert_eq!(resolve_language(&unknown_tags, 0), Language::En);
    }

    #[test]
    fn format_end_task_appends_count_only_when_multiple_roots() {
        let ja = Language::Ja.strings();
        assert_eq!(format_end_task(ja, 0), "タスクを終了");
        assert_eq!(format_end_task(ja, 1), "タスクを終了");
        assert_eq!(format_end_task(ja, 3), "タスクを終了 (3)");
    }

    #[test]
    fn all_locale_entries_have_non_empty_strings() {
        for entry in LOCALES {
            assert!(!entry.strings.end_task.is_empty());
            assert!(!entry.strings.tray_exit.is_empty());
            assert_eq!(Language::from_tag(entry.tag), Some(entry.lang));
        }
    }
}
