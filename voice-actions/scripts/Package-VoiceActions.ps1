#requires -Version 7.6
[CmdletBinding()]
param(
    [ValidatePattern('\A[Bb](?:[7-9]|[1-9][0-9]+)\z')]
    [string]$Version = 'B9',
    [string]$ReleaseDirectory,
    [string]$Recorder
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$root = Split-Path -Parent $PSScriptRoot
$repo = Split-Path -Parent $root
$native = Join-Path $repo 'desktop/src-tauri'
$release = if ($ReleaseDirectory) { $ReleaseDirectory } else { Join-Path $native 'target/release' }
$portable = Join-Path $root 'portable'
$Version = $Version.ToUpperInvariant()
$packageName = "SottoVoiceActions-$Version"
$archiveRoot = 'SottoVoiceActions'
$zipPath = Join-Path $portable "$packageName-win-x64.zip"
if (Test-Path -LiteralPath $zipPath) { throw "Archive already exists: $zipPath" }

$sources = [ordered]@{
    'SottoVoiceActions.exe' = Join-Path $release 'Sotto.exe'
    'LICENSE.txt' = Join-Path $repo 'LICENSE'
    'GIGAAM-RUNTIME-LICENSE.txt' = Join-Path $release 'GIGAAM-RUNTIME-LICENSE.txt'
    'RUSSIAN-DICTIONARY-LICENSE.txt' = Join-Path $native 'resources/spelling/README_ru_RU.txt'
}
$sources['SottoSkydiveMic.exe'] = Join-Path $release 'SottoSkydiveMic.exe'
foreach ($dll in @(
    'onnxruntime.dll'
    'onnxruntime_providers_shared.dll'
    'sherpa-onnx-c-api.dll'
    'sherpa-onnx-cxx-api.dll'
    'sotto-gigaam-runtime.dll'
)) {
    $sources[$dll] = Join-Path $release $dll
}
$sources['SottoTakes.exe'] = if ($Recorder) { $Recorder } else { Join-Path $root '.sotto-tools/SottoTakes.exe' }
$sources['resources-default.json'] = Join-Path $root 'Skydive/resources.json'
$sources['FL-Studio.md'] = Join-Path $root 'Skydive/FL-Studio.md'
$sources['Skydive.txt'] = Join-Path $root 'Skydive/Инструкция для Skydive.txt'
$appBytes = [IO.File]::ReadAllBytes($sources['SottoVoiceActions.exe'])
foreach($module in 'SottoTakes.exe','SottoSkydiveMic.exe') {
    $moduleHash=(Get-FileHash -LiteralPath $sources[$module]).Hash
    if(![Text.Encoding]::ASCII.GetString($appBytes).Contains($moduleHash)){ throw "Модуль не соответствует EXE — $module" }
}
foreach ($source in $sources.Values) {
    $item = Get-Item -LiteralPath $source
    if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $item.Length -eq 0) {
        throw "Ожидается обычный непустой файл — $source"
    }
}

$journalNote = "На странице «Голосовые команды» доступен журнал. Он хранит до 50 последних событий только в памяти приложения. Звук, имена и расшифровки в журнал не попадают. История и журналы учитывают общие ограничения хранения. Для вручную сохранённых WAV в «Записи звука» есть переход в папку и удаление с подтверждением.`r`n`r`n"
$listeningSetup = 'Включите «Постоянное прослушивание» и подтвердите запрос Windows (UAC) для SottoSkydiveMic.exe. Один переключатель включает ожидание слова, вызов Skydive и автоматическую отправку Ctrl+D после проверок. По умолчанию ожидание выключено. В голосовом режиме голос и изображение экрана могут передаваться OpenAI и расходовать лимиты.'
$activation = @'
В тишине скажите «Джарвис» и сделайте паузу. На фоне музыки или внутри длинной реплики обратитесь явно, например «Эй, Джарвис» или «Джарвис, включись». Sotto проверяет непрерывную речь по частям. В таком потоке одного имени недостаточно. Другой человек или запись из колонок тоже могут произнести обращение. Определения владельца голоса нет.
В разделе «Качество распознавания» нажмите «Настроить». По умолчанию выбран режим «Сбалансированный», включены автоматическая чувствительность, определение речи, подавление шума и подбор вариантов. Режим «Расширенный» (прежний «Чувствительный») учитывает больше вариантов произношения имён от пяти букв.
Можно исключить отдельные варианты или выключить «Исправлять похожие слова» для точного совпадения. Прежний режим «Строгий» загрузится как «Сбалансированный» с выключенной настройкой «Исправлять похожие слова». При выключенном ожидании кнопка «Проверить распознавание» проверяет одну фразу без обращения к Skydive.
5. Список слов редактируется в разделе «Голосовые команды». Нажмите «Добавить» или Enter для нового обращения. По умолчанию в списке есть «Джарвис» и «Jarvis». Добавьте «Крипто Док», если хотите говорить «Эй, Крипто Док».
'@
$safety = @'
Голосовой режим Skydive
Сама Sotto работает с обычными правами. Оставьте SottoSkydiveMic.exe рядом с SottoVoiceActions.exe. Если прослушивание включено, Windows запросит разрешение при следующем запуске Sotto. Одного подтверждения хватает на сеанс. Если вы отменили запрос, диктовка доступна, а ожидание слова на паузе. Кнопка «Подключить» позволяет повторить запрос.

Sotto делает одну попытку запуска. Если панель уже готова к вводу, повторно её не открывает. Только при фокусе Skydive, выключенном значке и отсутствии захвата модуль может один раз отправить Ctrl+D. Не переключайте окна и не нажимайте клавиши во время запуска. Значок проверен на тёмной панели Control computer 358 × 103 при масштабе Windows 125 %. При другой теме, масштабе или обновлении Skydive автоматическое нажатие может не сработать.

Как завершить разговор
Скажите Skydive «Выключись и прекрати прослушивание». Если микрофон остался активным, нажмите «Стоп» в самом Skydive. Сворачивание панели или выключение ожидания в Sotto не останавливает Skydive.

После разговора Sotto автоматически ждёт устойчивого подтверждения от Windows. Оставлять панель видимой и нажимать «Проверить» не нужно. Если Windows не даёт однозначного ответа, Sotto продолжает проверять в фоне. После неудачной попытки возможна короткая пауза. Новый вызов возможен только по новой фразе.

Локальная проверка не определяет расход лимита. Доступ к экрану Screen Recording предоставляет сам пользователь. Sotto не подтверждает это разрешение.
'@
$setup = @'
Установка и обновление
1. Дождитесь окончания диктовки и выйдите из Sotto через значок в трее. Перед обновлением сделайте резервную копию всей текущей папки, включая data, в отдельном месте. Дождитесь завершения копирования. Храните копию у себя — в ней есть личные данные.
2. Используйте одну постоянную папку portable\SottoVoiceActions. При первом переходе с B6 после резервного копирования переименуйте папку SottoVoiceActions-B6 в SottoVoiceActions, только если новой папки ещё нет. Для чистой установки распакуйте папку SottoVoiceActions из ZIP в portable.

При обновлении скопируйте только содержимое папки SottoVoiceActions из ZIP в ту же папку установки с заменой файлов программы. Не создавайте ещё одну вложенную папку SottoVoiceActions. Не удаляйте и не заменяйте data. В ней остаются модели, настройки и история. Личного профиля в ZIP нет.

Сверьте SHA-256 файлов программы с SHA256SUMS.txt. При несовпадении не запускайте программу. Восстановите резервную копию. После успешной проверки запустите SottoVoiceActions.exe из постоянной папки. Убедитесь, что рядом лежат portable.flag и все DLL, а в Sotto сохранились выбранная модель, слова активации, настройки и история.

Запись звука
В разделе «Запись звука» нажмите «Начать запись». Рекордер начнёт через 3 секунды. Нажмите «Стоп и сохранить» или дождитесь 60 секунд. В папке data\Skydive\FL Studio\Takes появится новый WAV без расшифровки. По умолчанию используется микрофон Windows. Имя файла в окне результата можно перетащить в Playlist. Запись не запускается вместе с Windows.

Для управления через Skydive создайте в меню «Пуск» ярлык «Записать звук для FL Studio» к SottoTakes.exe с аргументом --record и ярлык «Памятка FL Studio для Skydive» к FL-Studio.md. В настройках Skydive добавьте текст из Skydive.txt. Подробности в FL-Studio.md. Открытие первого ярлыка запускает один отсчёт, затем микрофон. У Skydive собственная голосовая сессия, которая может оставаться активной после сохранения WAV.

Настройка голосовой активации
'@
$readme = @"
Sotto Voice Actions · $Version · Windows x64

$setup
3. В разделе «Модели» выберите локальную модель и дождитесь её загрузки. В разделе «Интеграции» откройте «Голосовые команды». $listeningSetup
4. $activation

Музыка и звук
Запустите Яндекс Музыку из Microsoft Store. Без обращения к Skydive скажите «Сделай потише», «Переключи трек», «Поставь на паузу», «Продолжи музыку», «Верни звук» или «Громкость музыки на 30 процентов». Доступность переключения зависит от плеера. «На компьютере потише» меняет громкость Windows. При 100% в микшере плеера «Погромче» может добавить 2 пункта в Windows. Эту настройку можно выключить. Раскройте группу в «Музыка и звук», чтобы изменить шаг или добавить фразы. При активном голосовом сеансе Skydive локальные команды пропускаются. Группа включена по умолчанию и зависит от общего переключателя.

Пока переключатель включён, Sotto слушает микрофон в ожидании слова даже в трее. Локальная модель анализирует короткие реплики на компьютере. Во время диктовки ожидание приостанавливается. Возможны ложные срабатывания, например при воспроизведении звука из колонок. Чтобы остановить ожидание, щёлкните по значку в трее правой кнопкой мыши и выберите «Выключить ожидание слова».

${journalNote}$safety

Уведомления сторонних компонентов включены в LICENSE.txt и отдельные файлы лицензий.
Основано на Sotto 0.5.1 от Stofl — https://github.com/stofll/Sotto
Это неофициальная локальная CPU-сборка. Обновления оригинала отключены. В комплект не входят модели речи и консольная утилита. Для интерфейса требуется Microsoft Edge WebView2.
"@

# Build only from the allowlist, never from a recursive directory copy.
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$payload = @($sources.Keys) + @('portable.flag', 'README.txt')
$files = $payload + 'SHA256SUMS.txt'
$work = Join-Path $portable (".$Version-" + [guid]::NewGuid().ToString('N'))
$staging = Join-Path $work 'payload'
$zipTemp = Join-Path $work 'package.zip'
[void][IO.Directory]::CreateDirectory($portable)
New-Item -ItemType Directory -Path $work | Out-Null
try {
    New-Item -ItemType Directory -Path $staging | Out-Null
    foreach ($entry in $sources.GetEnumerator()) {
        [IO.File]::Copy($entry.Value, (Join-Path $staging $entry.Key))
    }
    # Keep the original MIT text intact at the start of the release license.
    # Reuse the existing manifest entry so B7 and B8 updaters accept it.
    $notices = [IO.File]::ReadAllText((Join-Path $root 'THIRD-PARTY-NOTICES.txt'))
    if (!$notices.StartsWith('Sotto Voice Actions B9 - third-party notices')) { throw 'Missing notices.' }
    [IO.File]::AppendAllText((Join-Path $staging 'LICENSE.txt'), "`r`n`r`n" + $notices, [Text.UTF8Encoding]::new($false))
    [IO.File]::WriteAllBytes((Join-Path $staging 'portable.flag'), [byte[]]@())
    [IO.File]::WriteAllText((Join-Path $staging 'README.txt'), $readme, [Text.Encoding]::UTF8)

    $hashes = @{}
    $manifest = $payload | Sort-Object | ForEach-Object {
        $hashes[$_] = (Get-FileHash -LiteralPath (Join-Path $staging $_) -Algorithm SHA256).Hash

        '{0}  {1}' -f $hashes[$_].ToLowerInvariant(), $_
    }
    $manifestPath = Join-Path $staging 'SHA256SUMS.txt'
    [IO.File]::WriteAllLines($manifestPath, [string[]]$manifest, [Text.Encoding]::ASCII)
    $hashes['SHA256SUMS.txt'] = (Get-FileHash -LiteralPath $manifestPath -Algorithm SHA256).Hash

    $archive = [IO.Compression.ZipFile]::Open($zipTemp, [IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($name in $files) {
            [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                $archive, (Join-Path $staging $name), "$archiveRoot/$name")
        }
    } finally { $archive.Dispose() }

    $archive = [IO.Compression.ZipFile]::OpenRead($zipTemp)
    try {
        if ($archive.Entries.Count -ne $files.Count) { throw 'Неожиданный состав ZIP.' }
        foreach ($name in $files) {
            $entry = $archive.GetEntry("$archiveRoot/$name")
            if ($null -eq $entry) { throw "В ZIP отсутствует $name" }
            $stream = $entry.Open()
            try {
                $actual = (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash
                if ($actual -ne $hashes[$name]) { throw "Ошибка SHA-256 в ZIP для $name" }
            } finally { $stream.Dispose() }
        }
    } finally { $archive.Dispose() }

    # Refuse extra files, directories and links in the published folder as well.
    $items = @(Get-ChildItem -LiteralPath $staging -Force)
    if ($items.Count -ne $files.Count) { throw "Неожиданный состав папки $Version." }
    foreach ($item in $items) {
        if ($item.PSIsContainer -or $item.Name -cnotin $files -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Посторонний объект в папке $Version."
        }
    }
    # Non-replacing moves also protect against simultaneous packagers.
    [IO.File]::Move($zipTemp, $zipPath)
} finally {
    # Never remove a published path or recursively delete unexpected content.
    if ([IO.Directory]::Exists($staging)) {
        foreach ($name in $files) { [IO.File]::Delete((Join-Path $staging $name)) }
        [IO.Directory]::Delete($staging)
    }
    [IO.File]::Delete($zipTemp)
    [IO.Directory]::Delete($work)
}
Write-Output $zipPath
