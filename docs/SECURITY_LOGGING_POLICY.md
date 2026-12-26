# Security Logging Policy

Цель: исключить попадание чувствительных данных в логи runtime и dev-окружения.

## Что считается чувствительным
- SIP credentials: `password`, `auth_id`, `Authorization`, `WWW-Authenticate` содержимое.
- PII: полный номер телефона, URI абонента, имя контакта в сочетании с номером.
- Полные SDP/headers payload-и, если содержат сетевые детали или идентификаторы.
- Ключи и соли SRTP, в том числе поля SDES `a=crypto` внутри SDP.

## Обязательные правила
- Не логировать пароли/токены/authorization headers ни при каких уровнях (`debug/info/warn/error`).
- Номера телефонов в логах маскировать (например `***1234`).
- Не выводить raw SDP в лог; допускается только мета-информация (например длина payload).
- Исключать ключевой материал из логов, событий интерфейса, отчётов и диагностических экспортов.
- Ошибки keychain логировать без секрета и без полного идентификатора пользователя.

## Dev grep-check (перед релизом)
Запускать из `calltrix/src-tauri`:

```powershell
# Поиск явных секретов в лог-шаблонах
Select-String -Path .\src\**\*.rs -Pattern 'password|Authorization:|WWW-Authenticate|SDP:\\n' -CaseSensitive:$false

# Поиск логов с потенциальным PII
Select-String -Path .\src\**\*.rs -Pattern 'Incoming call|MESSAGE from|Subscribing to presence|Auto-registering account' -CaseSensitive:$false
```

## Релизный чеклист
- Логи не содержат пароли и auth headers.
- В SIP логах нет raw SDP dumps.
- Номера/идентификаторы в логах маскированы.
- В отчёте о проверке укажите результат поиска без фрагментов логов и персональных данных.
