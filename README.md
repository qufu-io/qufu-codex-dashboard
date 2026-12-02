# Qufu Codex Dashboard

Understand your Codex usage in one compact desktop window. Track local sessions, complete tasks, API-equivalent costs and account limits — with a clear distinction between measured data and estimates.

[![Source checks](https://github.com/qufu-io/qufu-codex-dashboard/actions/workflows/ci.yml/badge.svg)](https://github.com/qufu-io/qufu-codex-dashboard/actions/workflows/ci.yml) [![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE) [![Latest release](https://img.shields.io/github/v/release/qufu-io/qufu-codex-dashboard)](https://github.com/qufu-io/qufu-codex-dashboard/releases/latest)

**Open source · MIT · Version 1.2.0 · Windows · Author: [alper@qufu.io](mailto:alper@qufu.io)**

**Future releases are Windows-only. Linux packages remain available in historical releases through 1.0.7. / Yeni resmî paketler yalnız Windows için üretilecek; Linux paketleri 1.0.7 ve önceki yayınlarda kalır.**

[Source](https://github.com/qufu-io/qufu-codex-dashboard) · [Contribute](CONTRIBUTING.md) · [Download 1.2.0](https://github.com/qufu-io/qufu-codex-dashboard/releases/tag/v1.2.0) · [Türkçe](#türkçe) · [English](#english) · [qufu.io](https://qufu.io)

<p align="center">
  <img src="docs/images/dashboard-1.0.6.png" width="300" alt="Qufu Codex Dashboard with illustrative workspace and task measurements">
</p>

*Illustrative data; no personal session information. / Örnek veriler; kişisel session bilgisi içermez.*


[What’s new / Yenilikler](docs/CHANGES-1.2.0.md) · [Changelog](CHANGELOG.md) · [Measurement methodology / Ölçüm yöntemi](docs/MEASUREMENTS.md) · [Privacy / Gizlilik](docs/PRIVACY.md)

| Measurement / Ölçüm | Source and meaning / Kaynak ve anlam |
| --- | --- |
| Tokens & Context | Official Codex measurements and CLI formulas / Resmî Codex ölçümleri ve CLI formülleri |
| Account limits | Official five-hour/weekly percentages / Resmî beş saatlik/haftalık yüzdeler |
| USD | Approximate API-equivalent cost; not your bill / Yaklaşık API eşdeğeri; fatura değildir |
| Quota capacity | Learned reference-token equivalent; not an official allowance / Öğrenilmiş referans token eşdeğeri; resmî kota değildir |

## Türkçe

Qufu Codex Dashboard, Codex kullanımını küçük bir masaüstü penceresinden takip etmeni sağlar. Tauri 2 ile geliştirilmiştir; Windows ve Linux üzerinde çalışır.

### Özellikler

- Workspace ve session seçimi; arşivlenmiş, internal ve subagent kayıtlarını ana listeden ayıran otomatik filtreleme.
- Session toplamı ve bir kullanıcı görev turunun tamamı için Input, Output, Cache tokenları ve tahmini USD maliyeti.
- Görev tüketimi, görev sonu context ve hesap genelindeki kota geçmişi için tıklayarak açılan küçük grafikler.
- Son 60 saniyeden hesaplanan canlı token/saniye değeri.
- Ölçülmüş context kullanımı ve session tarafından bildirilen context kapasitesi.
- 5 saatlik ve haftalık hesap limitleri, reset sayaçları ve veri yeterliyse açıkça işaretlenmiş tahmini token eşdeğerleri.
- Detaylar panelinde subagent tüketimi, model dökümü ve hesap abonelik türü.
- Her zaman üstte, sistem tepsisi, hatırlanan pencere ayarları, şeffaflık, koyu/açık tema ve Türkçe/İngilizce dil seçimi.
- Varsayılan açık Auto Follow; seçili Desktop session doğrulanamıyorsa manuel seçimi korur.

### İndirme ve kurulum

Uygulama **ücretsiz ve MIT lisanslı açık kaynaklıdır**. [Kaynak kodunu](https://github.com/qufu-io/qufu-codex-dashboard) inceleyebilir, değiştirebilir ve lisans koşullarıyla paylaşabilirsin. İndirme için GitHub hesabı gerekmez.

1. [1.2.0 sürümünü aç](https://github.com/qufu-io/qufu-codex-dashboard/releases/tag/v1.2.0).
2. **Assets** bölümünü genişlet.
3. İşletim sistemine uygun paketi indir:

| Platform | Paket | Kurulum |
| --- | --- | --- |
| Windows x64 | `*_x64-setup.exe` | Dosyayı çalıştır; kurulumdan sonra Başlat menüsünden aç. |
| Windows x64, taşınabilir | `QufuCodexDashboard-1.2.0.exe` | Dosyayı çalıştır. WebView2 kurulu olmalı. |

**Gereksinimler:** Yerel session verisi oluşturan Codex kurulumu. Canlı hesap limitleri için oturum açılmış Codex CLI (`codex` komutu PATH üzerinde) gerekir. Windows kurucusu WebView2'yi kontrol eder; eksikse internetten indirip otomatik kurar. WebView2 kurulumu başarısız olursa uygulama kurulumu durur. Linux'ta WebKitGTK 4.1 ve çalışan bir masaüstü oturumu gerekir; GNOME'da tray için AppIndicator eklentisi gerekebilir. Wayland, pencere konumunu ve her zaman üstte davranışını sınırlandırabilir.


**Güncelleme:** Kurucuyu elle çalıştırmadan önce tepsiden uygulamayı tamamen kapat. Yeni sürümlerde bunun için **Takibi durdur ve çık** düğmesini kullan.

### Kullanım

Sürüm, güncelleme kontrolü ve Qufu/yazar bilgisi Settings kapalıyken de alt bölümde görünür.

Üstteki workspace/session adına tıklayıp takip edeceğin session'ı seç. Detaylar paneli model ve subagent dökümünü gösterir. Ayarlardan dil, tema, şeffaflık ve her zaman üstte seçeneklerini değiştirebilirsin.

Alt satır son limit güncelleme saatini gösterir; eski veride ne kadar süre geçtiği belirtilir.

Varsayılanlar: İngilizce, %33 şeffaflık, 300 piksel genişliğinde kompakt görünüm. Settings ve Details açıldığında da genişlik 300 piksel kalır. Haftalık gösterim varsayılan API $ olup Token görünümüne geçilebilir. Yükseklik içeriğe uyar; pencere ve sonraki tercihler hatırlanır. Context %80'i, hesap limitleri %90'ı aşınca ilgili bar ve yüzde uyarı rengine döner.

### Veriler ve hesaplama

**Birden fazla hesap:** Kota öğrenimi resmî limit yanıtının hesap kimliğiyle ayrılır. Kimlik yerel SHA-256 koduna dönüştürülür; e-posta veya auth dosyası okunmaz. Hesap geçişi ve 90 saniyeden uzun gözlem boşluğu yeni aralık başlatır. Eski kimliksiz kayıtlar korunur ancak yeni hesap modeline atanmaz. Sadece haftalık limit varsa haftalık gösterge ve bağımsız haftalık model çalışır. Kimlik gelmezse yüzde görünür, kapasite kalibrasyonu yapılmaz. Aynı anda farklı hesapların kullanımı veya gözlenemeyen hızlı geçişler kesin ayrılamaz.

Session toplamı aynı sohbetin tüm geçmişidir; hesap başına kota tüketimi değildir. Kota grafikleri mevcut doğrulanmış hesaba aittir.


- Yerel Codex metadata ve session kayıtları salt okunur kullanılır. `CODEX_HOME` ayarlıysa bu klasör, yoksa `~/.codex` okunur. Liste keşfinde tarih sınırı veya elle yazılmış session adları yoktur.
- Cache, Input'un; reasoning, Output'un alt kümesidir. Toplamda tekrar eklenmez. Ana session ve subagent tüketimleri ayrı sunulur.
- Bilinmeyen kullanım veya fiyat sıfır gösterilmez. Son istek bir **kullanıcı görev turunun tamamıdır**; devam eden, tamamlanan ve kesilen görevler ayrılır. Farklı modellerin USD maliyetleri yanıt bazında hesaplanır. CLI Used = Input − Cache + Output; Raw Total = Input + Output.
- USD tutarları API eşdeğeri tahmindir; abonelik faturası değildir. Resmi [OpenAI fiyatları](https://developers.openai.com/api/docs/pricing) her açılışta kontrol edilir; erişilemezse son geçerli fiyat, ilk açılışta ise dahil edilen fiyat tablosu kullanılır.
- Context miktarı ölçülmüş değerdir; yüzde, CLI’ın 12.000 token baseline düzeltmesi ve yuvarlamasıyla hesaplanır. Kapasite abonelikten tahmin edilmez.
- Hesap limitleri `account/rateLimits/read` üzerinden alınır. OpenAI sabit token kotası bildirmez. `≈` işaretli miktarlar, yerel token tüketimi ile limit yüzdesi değişiminden öğrenilen efektif kapasite tahminidir; resmi kota veya hesap genelinde ölçülmüş harcama değildir. Kapasite için yeterli/güvenilir veri yoksa doğrulanmış yerel tüketim korunur, kapasite bilinmiyor gösterilir. Başka cihaz ve bulut kullanımı tahminlerin doğruluğunu etkileyebilir.
- Kota kapasitesi sabit bir cache dışı input eşdeğerinde gösterilir. Beş saatlik N/C/O ağırlıkları gerçek gözlemlerden öğrenilir; haftalık hesap kendi haftalık yüzde gözlemlerinden ayrı N/C/O ağırlıkları öğrenir; pencereler arasında dönüşüm oranı veya ortak katsayı kullanılmaz. Yetersiz veri kesin kapasiteye dönüştürülmez. [Teknik yöntem ve sınırlar](docs/MEASUREMENTS.md).
- Yerel kullanım kaydı bulunmayan bulut/ChatGPT sohbetleri listelenmez. Auto Follow doğrulanmış Desktop seçimi bulunamazsa manuel kalır.

### Gizlilik ve paylaşım

Uygulama konuşmaları ve kullanım kayıtlarını bir dashboard sunucusuna yüklemez; kimlik doğrulama token dosyalarını okumaz. Ağ erişimi resmi fiyat kontrolü, kurulu Codex'in hesap limit okuyucusu ve GitHub güncelleme kontrolü/indirmesi içindir.

Ana pencere → **Güncellemeleri kontrol et** ile yeni sürümü sorgulayabilirsin. Yeni sürüm bulunduğunda **İndir ve kur** düğmesine tıklaman gerekir; kurulum kendiliğinden başlamaz. Paket imzası ve imzalanmış sürüm numarası doğrulanır. Windows kurulum sırasında kapanabilir; Linux'ta uygulama yeniden başlatılır. GitHub düğmesiyle tüm sürümleri tarayıcıda açabilirsin. İnternet veya yayın manifesti erişilemezse kontrol başarısız olarak gösterilir; uygulama güncelmiş gibi davranmaz.

Kaynak kodu ve projenin özgün varlıkları [MIT lisansı](LICENSE) altındadır. Üçüncü taraf bileşenlerin kendi lisansları korunur. [Lisans geçişi](docs/LICENSING.md), eski 1.0 kurulum paketlerinde görünen freeware metnini de açıklar.

## English

Qufu Codex Dashboard is a compact Tauri 2 desktop monitor for local Codex usage on Windows and Linux.

### Features

- Workspace/session picker with automatic filtering of archived, internal and linked agent records.
- Session totals and complete user-task Input, Output and Cache tokens, with separate API-equivalent costs.
- Small, click-to-open charts for task usage, measured end-of-task context and global quota history.
- Live tokens/second, calculated from the preceding 60 seconds.
- Measured context usage and the capacity reported by the session.
- Five-hour and weekly account limits, reset timers and clearly marked approximate token equivalents when calibration is available.
- Model breakdown, subscription type and separate subagent consumption in Details.
- Tray integration, always-on-top, remembered window settings, transparency, dark/light themes and English/Turkish localization.
- Auto Follow is enabled by default and preserves manual selection when the selected Desktop session cannot be verified.

### Download and install

The application is **free and open source under MIT**. [Browse, modify and contribute to the source](https://github.com/qufu-io/qufu-codex-dashboard). Downloads are public and require no GitHub account.

Open [Release 1.2.0 → Assets](https://github.com/qufu-io/qufu-codex-dashboard/releases/tag/v1.2.0) and select your package:

| Platform | Package | Installation |
| --- | --- | --- |
| Windows x64 | `*_x64-setup.exe` | Run the installer, then open the app from the Start menu. |
| Windows x64 portable | `QufuCodexDashboard-1.2.0.exe` | Run the executable; WebView2 must be installed. |

Local Codex session records are required. Live account limits require a signed-in Codex CLI available as `codex` on PATH. The Windows installer detects WebView2 and automatically downloads/installs it when missing; this requires internet access. Installation stops if the runtime cannot be installed. Linux requires WebKitGTK 4.1 and a graphical session; GNOME may need an AppIndicator extension for the tray. Wayland can restrict window positioning and always-on-top behavior.

Before running a standalone installer, exit the running app from the tray. In new versions, use **Stop monitoring and exit**.

### Use and accuracy

The footer shows the last limit-update time and the age of stale data.

Version, update checking and the Qufu/author footer stay visible when Settings is closed.

Select a workspace/session from the header. Open Details for model and subagent usage, or Settings for appearance and language. Defaults are English, 33% transparency and a 300 px compact window that fits its content. Preferences persist. Context warns above %80; account limits warn above %90.

Local metadata and logs are read without modification from `CODEX_HOME`, or `~/.codex`. Session discovery has no date cutoff or hard-coded names. Cache is included in Input and reasoning in Output; neither is added twice. Response IDs deduplicate usage, while main and linked-agent counters remain separate. Last request covers a complete user-task turn, with active, completed and interrupted states. Each response uses its own model/tier for USD. CLI Used = Input − Cache + Output; Raw Total = Input + Output. Known cost/agent subtotals remain visible when other records are missing; partial and approximate values are marked. Price lookup preserves service tiers and normalizes reasoning-effort aliases without treating effort as a separately billed model.

Unknown values remain unavailable. USD is an API-equivalent estimate, not a subscription bill. The official [OpenAI pricing table](https://developers.openai.com/api/docs/pricing) is checked on every launch, with last-good cache and bundled first-launch fallback. Context uses measured usage, session-reported capacity and the CLI’s 12,000-token baseline/rounding, never a subscription-based capacity guess.

Account percentages come from the installed Codex `account/rateLimits/read` interface. OpenAI does not report a fixed token allowance. Fractions marked `≈` are effective token capacities learned from local tokens and observed limit-percentage changes, not official quotas or measured account-wide spending. The initial ratio estimate transitions to positive robust ridge regression when sufficient observations exist. The five-hour model learns nonnegative N/C/O weights independently of API prices. Weekly capacity learns its own weights from weekly percentage observations; neither window uses a cross-window conversion ratio or the other window’s coefficients. Both use a fixed uncached-input-equivalent reference unit, with empirical held-out errors in tooltips. See the [methodology and limitations](docs/MEASUREMENTS.md). Local SQLite observations survive restarts without a 14-day cutoff. Unstable calibration leaves capacity unavailable while preserving known local usage; other devices and cloud use can affect accuracy. Cloud/ChatGPT conversations without local usage records are not listed. Auto Follow keeps manual selection when Desktop selection cannot be verified.

The app does not upload conversations or usage logs to a dashboard server and does not read authentication token files. Network activity is limited to public pricing requests, the installed Codex account reader, and GitHub update checks/downloads.

### Account identity and calibration

Quota learning is isolated by the explicit account ID in the official rate-limit response. The ID is converted to a local SHA-256 pseudonym; the dashboard reads neither email nor authentication files. Observed account switches and gaps over 90 seconds interrupt training. Unidentified historical records are retained but are not assigned to a newly identified account. Weekly-only accounts keep their weekly indicator and independent model. Missing identity leaves official percentages visible and capacity calibration unavailable. Concurrent accounts or unobserved rapid switches cannot be reliably attributed. Session totals still cover the entire local conversation; quota charts cover the current verified account.

### Updates and license


Click **Check for updates** in the main window. When a newer release is found, click **Download and install** to approve installation. The package signature and signed version are verified first. Windows may close during installation; Linux restarts the app afterward. The GitHub button opens the releases page. A failed network or missing release manifest is reported as a failed check, never as proof that the app is current.

Source code and installers now share this repository. Versions 1.0.4 and later use this repository for signed in-app updates. Versions 1.0.3 and earlier still point at the previous downloads repository and require a manual install of the current release.

The source and original project assets are available under the [MIT license](LICENSE). Third-party components retain their own licenses. See the [license transition](docs/LICENSING.md) for the legacy freeware wording still embedded in previously published 1.0 installers.

## Development / Geliştirme

See [Windows/Linux setup, tests and unsigned local builds](docs/DEVELOPMENT.md). / Windows/Linux kurulumu, testler ve imzasız yerel derleme için [geliştirme rehberini](docs/DEVELOPMENT.md) oku.

```sh
npm ci
npx playwright install chromium
npm run build
cargo test --locked --manifest-path src-tauri/Cargo.toml --lib
npm test
npm run tauri -- dev
```

See the [measurement contract](docs/MEASUREMENTS.md), [privacy policy](docs/PRIVACY.md) and [version history](CHANGELOG.md).

CI runs frontend, Rust and synthetic UI checks on Windows and Ubuntu. Pull requests do not receive signing secrets. Official signed installers and updates remain in the [downloads repository](https://github.com/qufu-io/qufu-codex-dashboard). See [release process](docs/RELEASE.md).

## Community / Topluluk

- [Contribution guide / Katkı rehberi](CONTRIBUTING.md)
- [Code of Conduct / Davranış kuralları](CODE_OF_CONDUCT.md)
- [Security policy / Güvenlik politikası](SECURITY.md)
- [Bug reports and feature requests / Hata ve özellik önerileri](https://github.com/qufu-io/qufu-codex-dashboard/issues/new/choose)

## Contributors / Katkıda bulunanlar

| Contributor / Katkıda bulunan | Role / Rol |
| --- | --- |
| [qufu-io](https://github.com/qufu-io) — [alper@qufu.io](mailto:alper@qufu.io) | Project owner and developer / Proje sahibi ve geliştirici |
| [OpenAI Codex](https://github.com/codex) | AI development assistant / Yapay zekâ geliştirme asistanı |

Development commits credit [qufu-io](https://github.com/qufu-io) as author and [Codex](https://github.com/codex) as AI co-author. / Geliştirme commitlerinde qufu-io yazar, Codex ise yapay zekâ ortak yazar olarak belirtilir.

## Author / Yazar

**[alper@qufu.io](mailto:alper@qufu.io)**

[qufu.io](https://qufu.io)

Copyright © 2026 alper@qufu.io. Licensed under [MIT](LICENSE). This is an independent community project, not an official OpenAI product or endorsement.

The in-app Qufu logo is supplied by the author. System icons use the approved Lucide Square Activity adaptation; see the [ISC license and attribution](docs/third-party/LUCIDE-LICENSE).

## Background monitoring and reset chime

The Windows installer starts Qufu Dashboard in the tray when you sign in. **Quit** closes the windows and keeps monitoring active. **Stop monitoring and exit** ends the process. You can disable automatic launch in Windows Startup Apps.

The monitor checks the signed-in account and scans local sessions for changes about every 10 seconds. A short poll gap, the same verified account and an advanced reset timestamp after the previous window expired are required for the alert. The first reading establishes a baseline. Simultaneous resets play one ten-second handbell. To use your own clip, save a PCM WAV as `reset-chime.wav` in the app configuration folder at `%APPDATA%\com.qufu.codexdashboard` and restart the app. The bundled chime is an original recording-style synthesis.

## Arka plan takibi ve teneffüs zili

Windows kurucusu uygulamayı oturum açıldığında sistem tepsisinde başlatır. **Çıkış** pencereleri kapatır ve kota takibi sürer. **Takibi durdur ve çık** uygulamayı tamamen kapatır. Otomatik başlangıcı Windows'un Başlangıç Uygulamaları ekranından kapatabilirsin.

Hesap kotası ve yerel oturumlardaki değişiklikler yaklaşık 10 saniyede bir kontrol edilir. Aynı doğrulanmış hesabın beş saatlik veya haftalık kotası sıfırlandığında varsayılan on saniyelik el çanı duyulur. İlk ölçüm başlangıç noktasıdır. Kendi zilin için bir PCM WAV dosyasını `%APPDATA%\com.qufu.codexdashboard` klasörüne `reset-chime.wav` adıyla koyup uygulamayı yeniden başlat.
