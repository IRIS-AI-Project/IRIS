//! Deterministic chat routing for explicit coding requests.
use super::*;
use crate::storage::Turn;

#[derive(Debug, PartialEq, Eq)]
enum Intent {
    Delegate,
    Status,
    Stop,
}

fn mentions_agent(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.contains("coding agent")
        || lower.contains("coding-agent")
        || (lower.contains("кодинг агент")
            || lower.contains("кодового агента")
            || lower.contains("кодовый агент")
            || lower.contains("кодинг-агент"))
}

fn intent(text: &str, has_session_tasks: bool) -> Option<Intent> {
    let lower = text.trim().to_lowercase();
    // Quoted examples, code blocks and negations must never execute tools.
    if lower.contains(['`', '"', '«', '»']) || lower.len() > 16000 {
        return None;
    }
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric() && c != '#')
        .filter(|s| !s.is_empty())
        .collect();
    let mut w = words.as_slice();
    if matches!(w.first(), Some(&"ирис" | &"iris")) {
        w = &w[1..];
    }
    if matches!(w.first(), Some(&"пожалуйста" | &"please")) {
        w = &w[1..];
    }
    if w.is_empty()
        || w.iter()
            .any(|s| matches!(*s, "не" | "нельзя" | "not" | "never" | "don't"))
    {
        return None;
    }
    let agent = mentions_agent(&lower);
    let task = has_session_tasks
        && w.iter()
            .any(|s| matches!(*s, "задачи" | "задачу" | "задача" | "task" | "tasks"));
    let reference = agent || task;
    if agent
        && matches!(
            w[0],
            "останови" | "остановить" | "отмени" | "прекрати" | "stop" | "cancel"
        )
    {
        return Some(Intent::Stop);
    }
    let status = matches!(w[0], "статус" | "status" | "progress" | "готово")
        || matches!(w[0], "покажи" | "show")
            && w.iter().any(|s| {
                matches!(
                    *s,
                    "статус" | "status" | "progress" | "результат" | "result" | "outcome"
                )
            })
        || matches!(w[0], "как" | "how")
            && w.iter()
                .any(|s| matches!(*s, "дела" | "идет" | "идёт" | "going"))
        || matches!(w[0], "что" | "what")
            && w.iter()
                .any(|s| matches!(*s, "сделал" | "выполнил" | "did" | "done"));
    if reference && status {
        return Some(Intent::Status);
    }
    let action = matches!(
        w[0],
        "напиши"
            | "создай"
            | "сделай"
            | "исправь"
            | "реализуй"
            | "измени"
            | "добавь"
            | "проверь"
            | "поручи"
            | "передай"
            | "попроси"
            | "write"
            | "create"
            | "fix"
            | "implement"
            | "change"
            | "add"
            | "test"
            | "delegate"
    );
    if !action {
        return None;
    }
    // Require a concrete programming target near the imperative. Generic
    // requests to write a letter about programming are intentionally excluded.
    if w.iter().skip(1).take(6).any(|s| {
        matches!(
            *s,
            "письмо"
                | "текст"
                | "статью"
                | "letter"
                | "email"
                | "essay"
                | "как"
                | "how"
                | "почему"
                | "why"
        )
    }) {
        return None;
    }
    // "Код" also means a verification or access code. Such requests do
    // not authorize a programming task.
    if w.iter().enumerate().any(|(i, s)| {
        matches!(*s, "код" | "кода" | "code")
            && (w.iter().take(i).rev().take(2).any(|prev| {
                matches!(
                    *prev,
                    "verification" | "confirmation" | "access" | "security" | "login" | "pin"
                )
            }) || w.iter().skip(i + 1).take(3).any(|next| {
                next.starts_with("подтвержден")
                    || next.starts_with("подтверждён")
                    || next.starts_with("активац")
                    || next.starts_with("доступ")
                    || next.starts_with("промо")
                    || next.starts_with("домофон")
                    || matches!(
                        *next,
                        "смс"
                            | "sms"
                            | "входа"
                            | "двери"
                            | "подъезда"
                            | "телефон"
                            | "карты"
                            | "verification"
                            | "confirmation"
                            | "access"
                            | "login"
                            | "security"
                            | "door"
                            | "pin"
                    )
                    || next.chars().all(|c| c.is_ascii_digit())
            }))
    }) {
        return None;
    }
    let target = w.iter().skip(1).take(10).any(|s| {
        matches!(
            *s,
            "код"
                | "кода"
                | "коде"
                | "скрипт"
                | "функцию"
                | "функция"
                | "программу"
                | "приложение"
                | "алгоритм"
                | "парсер"
                | "калькулятор"
                | "api"
                | "code"
                | "script"
                | "function"
                | "program"
                | "app"
                | "algorithm"
                | "parser"
                | "calculator"
        )
    });
    // Questions and requests for explanations do not match the imperative.
    (target && (!matches!(w[0], "поручи" | "передай" | "попроси" | "delegate") || agent))
        .then_some(Intent::Delegate)
}

fn status_label(status: &str, ru: bool) -> &'static str {
    match (status, ru) {
        ("pending", true) => "в очереди",
        ("running", true) => "выполняется",
        ("waiting_for_input", true) => "ожидает ответа",
        ("review_ready", true) => "готова к проверке",
        ("applied", true) => "применена",
        ("failed", true) => "завершилась с ошибкой",
        ("cancelled", true) => "отменена",
        ("conflicted", true) => "конфликт изменений",
        ("pending", false) => "queued",
        ("running", false) => "running",
        ("waiting_for_input", false) => "waiting for input",
        ("review_ready", false) => "ready for review",
        ("applied", false) => "applied",
        ("failed", false) => "failed",
        ("cancelled", false) => "cancelled",
        ("conflicted", false) => "conflicted",
        (_, true) => "неизвестен",
        (_, false) => "unknown",
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_programming_requests_are_delegated() {
        for text in [
            "Ирис, напиши функцию сортировки на Python",
            "Исправь ошибку в коде",
            "Please implement a Rust function",
            "Передай Coding Agent задачу написать скрипт",
        ] {
            assert_eq!(intent(text, false), Some(Intent::Delegate), "{text}");
        }
        for text in [
            "Что такое Coding Agent?",
            "Объясни как написать код",
            "Напиши письмо про Python",
            "Напиши письмо о программировании",
            "Исправь ошибку в тексте",
            "Проверь файл",
            "Проверь файл Python",
            "Проверь проект",
            "Напиши код подтверждения",
            "Напиши код для входа",
            "Write the verification code",
            "Напиши код 1234",
            "Напиши код от двери",
            "Напиши код из SMS",
            "Не исправляй код",
            "Напиши как работает код",
            "Мне нравится программирование",
            "Can you explain a function?",
            "`fix the code`",
            "Покажи пример кода",
        ] {
            assert_eq!(intent(text, true), None, "{text}");
        }
    }

    #[test]
    fn task_controls_require_a_coding_reference() {
        assert_eq!(
            intent("Как дела у Coding Agent?", false),
            Some(Intent::Status)
        );
        assert_eq!(intent("Останови Coding Agent", false), Some(Intent::Stop));
        assert_eq!(intent("Статус задачи", true), Some(Intent::Status));
        assert_eq!(intent("Отмени задачу", true), None);
        assert_eq!(intent("Stop the task", true), None);
        assert_eq!(intent("Статус задачи", false), None);
        assert_eq!(intent("Останови музыку", true), None);
        assert_eq!(intent("Что такое Coding Agent?", true), None);
    }

    #[test]
    fn task_status_is_localized() {
        assert_eq!(status_label("running", true), "выполняется");
        assert_eq!(status_label("waiting_for_input", true), "ожидает ответа");
        assert_eq!(status_label("review_ready", false), "ready for review");
        assert_eq!(status_label("unexpected", true), "неизвестен");
    }
}

fn russian(text: &str) -> bool {
    text.chars().any(|c| {
        ('а'..='я').contains(&c.to_lowercase().next().unwrap_or(c)) || c == 'ё' || c == 'Ё'
    })
}

pub(crate) async fn chat_action(
    c: &Core,
    turn: &Turn,
    cancel: &CancellationToken,
) -> Option<(&'static str, String, Option<String>)> {
    let text = &turn.user.content;
    let ru = russian(text);
    // Cheap prefilter avoids touching storage for ordinary conversation.
    if intent(text, true).is_none() {
        return None;
    }
    let session = turn.user.session_id.clone()?;
    let has_tasks = {
        let session = session.clone();
        c.store
            .call(move |p| {
                Ok(p.db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM coding_tasks WHERE session_id=?)",
                    [session],
                    |r| r.get::<_, bool>(0),
                )?)
            })
            .await
            .unwrap_or(false)
    };
    let intent = intent(text, has_tasks)?;
    let say = |r: &str, e: &str| if ru { r.to_owned() } else { e.to_owned() };
    if cancel.is_cancelled() {
        return Some(("failed", say("Запрос отменён.", "Request cancelled."), None));
    }
    if intent != Intent::Delegate {
        let stop = intent == Intent::Stop;
        let key = session.clone();
        let result = c.store.call(move |p| {
            let tx = p.db.transaction()?;
            if stop {
                let active: u32 = tx.query_row(
                    "SELECT count(*) FROM coding_tasks WHERE session_id=? AND status IN ('pending','running','waiting_for_input')",
                    [&key], |r| r.get(0),
                )?;
                if active > 1 {
                    return Ok(Some((String::new(), "ambiguous".to_owned())));
                }
            }
            let task: Option<(String, String)> = tx.query_row(
                "SELECT id,status FROM coding_tasks WHERE session_id=? ORDER BY CASE WHEN status IN ('pending','running','waiting_for_input') THEN 0 ELSE 1 END,created_at DESC LIMIT 1",
                [key], |r| Ok((r.get(0)?, r.get(1)?)),
            ).optional()?;
            if stop && let Some((id, status)) = &task
                && matches!(status.as_str(), "pending" | "running" | "waiting_for_input")
            {
                tx.execute("UPDATE coding_tasks SET cancellation_requested=1,status=CASE WHEN status='running' THEN status ELSE 'cancelled' END,updated_at=? WHERE id=?", params![now(), id])?;
                cancel_queued_jobs(&tx)?;
                event(&tx, id, "task.cancel_requested", "Cancellation requested")?;
            }
            tx.commit()?;
            Ok(task)
        }).await;
        return Some(match result {
            Ok(Some((_, state))) if state == "ambiguous" => (
                "failed",
                say(
                    "В диалоге несколько активных задач Coding Agent. Выбери задачу в его разделе.",
                    "Several Coding Agent tasks are active in this conversation. Select one in Coding Agent.",
                ),
                None,
            ),
            Ok(Some((id, state)))
                if stop
                    && matches!(state.as_str(), "pending" | "running" | "waiting_for_input") =>
            {
                c.coding.cancel(&id);
                c.coding.wake.notify_one();
                (
                    "completed",
                    say(
                        "Запрос на остановку задачи Coding Agent отправлен.",
                        "A stop request was sent to the Coding Agent task.",
                    ),
                    Some(id),
                )
            }
            Ok(Some((id, _))) if stop => (
                "completed",
                say(
                    "Активных задач Coding Agent в этом диалоге нет.",
                    "There are no active Coding Agent tasks in this conversation.",
                ),
                Some(id),
            ),
            Ok(Some((id, state))) => (
                "completed",
                if ru {
                    format!(
                        "Последний статус задачи Coding Agent — {}. Подробности доступны в разделе Coding Agent.",
                        status_label(&state, true)
                    )
                } else {
                    format!(
                        "The latest Coding Agent task status is {}. Details are in Coding Agent.",
                        status_label(&state, false)
                    )
                },
                Some(id),
            ),
            Ok(None) => (
                "completed",
                say(
                    "Задач Coding Agent в этом диалоге нет.",
                    "There are no Coding Agent tasks in this conversation.",
                ),
                None,
            ),
            Err(_) => (
                "failed",
                say(
                    "Не удалось прочитать состояние задачи.",
                    "Could not read the task status.",
                ),
                None,
            ),
        });
    }
    let settings = c
        .store
        .call(|p| {
            Ok((
                accepting(p),
                p.settings.public()["coding_auto_delegate"] == true,
            ))
        })
        .await;
    if !matches!(settings, Ok((true, true))) || c.coding.key.is_none() {
        if !mentions_agent(text) {
            return None;
        }
        return Some((
            "failed",
            say(
                "Coding Agent недоступен или автоделегирование выключено. Задача не передана.",
                "Coding Agent is unavailable or automatic delegation is off. No task was delegated.",
            ),
            None,
        ));
    }
    let available = tokio::select! {
        _ = cancel.cancelled() => false,
        ok = docker(&["image", "inspect", IMAGE]) => ok,
    };
    if !available {
        return Some((
            "failed",
            say(
                "Локальная среда Docker для Coding Agent недоступна. Задача не передана.",
                "The local Coding Agent Docker environment is unavailable. No task was delegated.",
            ),
            None,
        ));
    }
    let objective = text.trim().to_owned();
    if !(3..=12000).contains(&objective.chars().count()) {
        return Some((
            "failed",
            say(
                "Описание задачи слишком короткое или длинное.",
                "The task description is outside the supported length.",
            ),
            None,
        ));
    }
    if text
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| {
            matches!(
                w,
                "проект"
                    | "проекте"
                    | "проекта"
                    | "репозиторий"
                    | "репозитории"
                    | "project"
                    | "repository"
            )
        })
    {
        return Some((
            "failed",
            say(
                "Для работы с существующим проектом выбери его при создании задачи в Coding Agent. Проект не передан.",
                "Select the existing project when creating the task in Coding Agent. No project was shared.",
            ),
            None,
        ));
    }
    let token = cancel.clone();
    let key = id();
    let task_id = key.clone();
    let result = c.store.call(move |p| {
        let s = p.settings.public();
        if token.is_cancelled() || !accepting(p) || s["coding_auto_delegate"] != true {
            return Ok(false);
        }
        let tx = p.db.transaction()?;
        tx.execute("INSERT INTO coding_tasks(id,session_id,objective,model,project_root,workspace_name,context_files_json,status,cancellation_requested,created_at,updated_at) VALUES(?1,?2,?3,?4,'',?5,'[]','pending',0,?6,?6)",
            params![key,session,objective,s["coding_model"].as_str(),s["coding_workspace_name"].as_str(),now()])?;
        queue(&tx, &key)?;
        tx.commit()?;
        Ok(true)
    }).await;
    match result {
        Ok(true) => {
            c.coding.wake.notify_one();
            Some((
                "completed",
                say(
                    "Задача поставлена в очередь Coding Agent. Ход работы доступен в его разделе.",
                    "The task was queued for Coding Agent. Progress is available in its section.",
                ),
                Some(task_id),
            ))
        }
        _ => Some((
            "failed",
            say(
                "Не удалось поставить задачу в очередь Coding Agent.",
                "Could not queue the Coding Agent task.",
            ),
            None,
        )),
    }
}
