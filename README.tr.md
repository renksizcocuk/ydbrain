# YDBrain

Her projenin hafızasını bir kasada tutan yerel masaüstü programı; hem senin hem de yapay zekâ kod ajanlarının ortak hafızası. **Kasa**, bir projenin Markdown notlarını tutan bir klasördür: kararları, olguları, dersleri, görevleri ve serbest notları. Her şey senin bilgisayarında kalır: hesap yok, telemetri yok, çalışırken internet kullanmaz. Motordan pencereye kadar Rust ile yazıldı.

![Bir proje kasasının beyin görünümü: hedefi, son devir notu, sıradaki görevler, yeniden yapılmayacaklar ve geçerli kararlar](.github/images/brain.png)

English: [README.md](README.md). Arayüz Türkçe, İngilizce ve Çince; kendi dil paketini de ekleyebilirsin (bkz. [Diller](#diller)).

## 60 saniyede başla (Windows 10 ya da 11)

1. [Sürümler sayfasından](https://github.com/renksizcocuk/ydbrain/releases/latest) `YDBrain-<sürüm>-setup.exe` dosyasını indirip çalıştır. Windows "Windows kişisel bilgisayarınızı korudu" diyebilir: **Ek bilgi**, sonra **Yine de çalıştır** (bkz. [Programlar neden imzalı değil](#programlar-neden-imzalı-değil)). Kurulum sihirbazı önce dilini sorar (İngilizce, Türkçe ya da Çince; YDBrain de o dille açılır), lisansı gösterir, önerilen klasörü ya da **Göz at** ile seçtiğin başka bir klasörü kullanır, masaüstü kısayolu teklif eder, yönetici izni istemeden kurar ve YDBrain'i açar.
2. Sol panelde **＋ kasa** düğmesine bas ve projene bir ad ver. Program kasayı senin için kurar.
3. Not yaz ya da kasanın durumunu, kararlarını ve derslerini görmek için beyin görünümünü aç (sol kenardaki beyin simgesi).
4. Kod ajanını bağla: beyin görünümündeki **Kılavuz** sekmesi yaygın ajanlar için gereken komutları senin kurulumunun yollarıyla gösterir; oradan kopyala. Kurulum programıyla kurulmuş YDBrain'de Claude Code için PowerShell'de komut şöyledir:

   ```text
   claude mcp add --scope user ydbrain -e YDBRAIN_AGENT=claude -- "$env:LOCALAPPDATA\Programs\YDBrain\ydbrain-cli.exe" mcp
   ```

Bundan sonra ajan her oturuma kasanın durumuyla başlar; verilen kararları ve öğrenilenleri kaydeder. Ajanlar YDBrain ile Model Context Protocol (MCP) üzerinden konuşur; MCP, kod ajanlarının yerel araçları kullanması için ortak bir yoldur.

## İndirileni doğrula

Her sürüm dosyasının yanında bir `.sha256` dosyası vardır. İndirme klasöründe PowerShell'de:

```text
(Get-FileHash .\YDBrain-<sürüm>-setup.exe).Hash -eq (Get-Content .\YDBrain-<sürüm>-setup.exe.sha256).Split(' ')[0]
```

Dosya sağlamsa `True` yazar. Zip için de aynısı geçerlidir.

## Programlar neden imzalı değil

YDBrain bireysel bir açık kaynak proje olduğu için kod imzalama sertifikası alınmamıştır; programlar imzasızdır. Windows SmartScreen'in ve bazı antivirüs programlarının ilk çalıştırmada uyarmasının nedeni budur. Programlar her durumda aynı çalışır. Elindeki kopyanın yayımlanan kopya olduğundan emin olmak için SHA-256 değerini yukarıda anlatıldığı gibi `.sha256` dosyasıyla karşılaştır. Kurulum programının indirebileceği Microsoft bileşenleri Microsoft imzalıdır; kurulum programı onları kurmadan önce bu imzayı kontrol eder.

## Kurma, güncelleme ve kaldırma

- **Kurulum programı** (`YDBrain-<sürüm>-setup.exe`): adım adım bir sihirbaz (dil, lisans, klasör, masaüstü kısayolu, ilerleme, bitiş). `%LOCALAPPDATA%\Programs\YDBrain` klasörünü önerir; yazabildiğin her klasör olur (`Program Files` gibi yönetici izni isteyen bir klasör olmaz). YDBrain'i Başlat menüsüne ve **Ayarlar › Uygulamalar** listesine ekler; kasaların seçtiğin klasördeki `vaults\` altındadır. Kurduktan sonra klasörü taşıma: ajanlar programa bu yolla bağlanır.
- **Taşınabilir** (`YDBrain-<sürüm>-windows-portable.zip`): zip'i çıkar ve `YDBrain.exe`'yi çalıştır. Ajanlar `ydbrain-cli.exe`'yi tam yoluyla başlattığı için taşınabilir kopya ilk açılışta kendini hiç yer değiştirmeyeceği standart klasöre, `%LOCALAPPDATA%\Programs\YDBrain` altına taşımayı teklif eder. Başka bir yerde tutup klasörü sonra taşırsan YDBrain bir sonraki açılışta bunu fark eder; ajanların ayarlarını (Claude Code, Codex, Gemini CLI, Antigravity) ve kendi kısayollarını yeni klasöre çevirir, değiştirdiği her dosyanın kopyasını `data\backups\agent-settings\` altında saklar; o sırada açık olan ajanları yeniden başlat.
- **Güncelleme:** YDBrain'i ve ajanlarını kapat (ajanlar `ydbrain-cli.exe`'yi açık tutar), sonra yeni kurulum programını çalıştır. Kurulum hiçbir dosyayı değiştirmeden önce `rollback\<eski sürüm>\` altında bir geri dönüş noktası oluşturur: eski program, bütün kasaların denetlenmiş bir imajı (yedek klasörü seçtiysen oraya da yazılır) ve program verisi. Yeni sürüm sonra her kasa dosyasını bu imajla karşılaştırır; denetim geçmezse eski program hemen geri konur. Sonradan sorun çıkarsa Başlat menüsündeki **YDBrain - Önceki sürüme dön** (ya da Ayarlar › Yedekleme › Önceki sürümler) programı, kasaları ve ayarları güncellemeden önceki hâline getirir; arada yazılan notlar silinmez, `vaults.after-<tarih>` klasörüne taşınır. Son iki geri dönüş noktası saklanır. Taşınabilir kopyada program dosyalarını değiştir, `vaults\` ve `data\` klasörlerini koru.
- **Kaldırma:** **Ayarlar › Uygulamalar** üzerinden kaldır; program dosyaları ve kısayolları silinir, kasaların, verilerin ve geri dönüş noktaların klasörde kalır. Taşınabilir kopyada klasörü silmen yeter.

YDBrain her zaman içinde bulunduğu klasörü kullanır: kasalar `vaults\`, program verisi `data\` klasöründe (`data\index\` altındaki arama dizini yoksa notlardan yeniden kurulur). Yedekleme için [Yedekleme](#yedekleme) bölümüne bak. Başka hiçbir şey kurman gerekmez: programlar kendi çalışma zamanlarını içinde taşır, pencere de Windows 10 ve 11 ile gelen Microsoft Edge WebView2 bileşenini kullanır. Kurulum programı Microsoft Visual C++ çalışma zamanının ve WebView2'nin kurulu olup olmadığına bakar; yalnız eksik olanı Microsoft'tan indirir, Microsoft imzasını doğrular ve kurar (taşınabilir program önce sorar). Bunun için bir kez internet gerekir; ikisi de kurulu olan bir bilgisayarda hiçbir şey indirilmez.

## Neler sunar

| | |
|---|---|
| **Düz dosyalar** | Kasa, ön maddeli (YAML) Markdown dosyalarından oluşan bir klasördür. Her düzenleyicide açılır; hiçbir şey kilitli kalmaz. |
| **Verilen karar verilmiş kalır** | Kararın bir durumu ve konusu hakkında bir hükmü vardır. Kabul edilen karar donar; yalnız aynı konuda yeni bir karar onun yerine geçebilir. |
| **Tek motor, iki kapı** | Pencere (sen) ve ajanlar (MCP sunucusu üzerinden) aynı motoru ve kuralları kullanır. |
| **Ajan kaydeder, sen onaylarsın** | Ajanlar yalnız senin verdiğin kararları (senin sözlerinle) kaydeder ya da öneride bulunur; gelen kutusunda sen onaylarsın. |
| **Dersler** | Her kartta öğrenilen tek bir şey; kaynakları ve türü belirtilmiş bağlantılarıyla, yeniden karşılaşıldıkça onaylanır. |
| **Geri bildirim** | Ajanlar bir kararı, olguyu ya da dersi doğru, yanlış ya da eskimiş diye işaretler; yanlış ve eskimiş olanlar denetlenene kadar sağlıkta ve STATUS'ta işaretli kalır. |
| **Sınırını bilen arama** | Sen ve ajanlar için tek sıralama: alan ağırlıklı BM25; kayıt türü, geri bildirim, tazelik ve notlar arası bağlantılarla güçlenir. Kalıcı dizin aramayı hızlı tutar; ajan araması karakter bütçesini aşmaz, dışarıda bıraktığını sayar, eşleşme yoksa bunu açıkça söyler. |
| **Güvenli yazma** | Taşımadan önce yedek, yeniden adlandırma ve taşımada geri alma, silme yok; aynı devir notu iki kez gelince tek kayıt kalır. |
| **Yedekleme** | Bütün kasaların imajı, seçtiğin klasöre (bulut sürücüsü klasörü, ağ diski, USB disk) belirlediğin sıklıkta yazılır ve yeni kasa olarak geri yüklenir. |
| **Güvenli güncelleme** | Her güncelleme önceki sürümü kasaların denetlenmiş imajıyla saklar; denetim geçmezse onu geri koyar, sonradan da tek tıkla ona dönülür. |
| **Çevrimdışı** | Pencere yalnız kendi motoruyla konuşur; ajan sunucusu stdio kullanır. Çalışırken ağ kullanılmaz. |

## Görünümler

Pencere notlarınla açılır; sol kenardaki simgeler diğer görünümlere geçer. (Görüntüler İngilizce arayüzden; arayüz Türkçe de kullanılabilir.)

| | |
|---|---|
| ![Notlar: kasa ağacı, bölünmüş görünümde bir not, özellikleri, bağlantıları ve başlıkları](.github/images/notes.png) | ![Kararlar: her biri hükmü, konusu ve sahibin onaylayıp onaylamadığıyla](.github/images/decisions.png) |
| ![Pano: bütün kasaların görevleri duruma göre](.github/images/board.png) | ![Kasa grafiği: her kasa bir lob, notlar noktalar, aralarında bağlantılar](.github/images/graph.png) |

| Görünüm | Ne yapar |
|---|---|
| **Notlar** | Kasaların dosya ağacı, sekmeli düzenleyici ve canlı önizleme, yan panel, bağlantılar ve geri bağlantılar, gömmeler, geri alınabilir dosya işlemleri, tam metin arama |
| **Beyin** | Kasanın durumu (kapsam başına), kararlar, kayıt, dersler, sahibin gelen kutusu, sağlık, kasa ayarları (tür, hedef, kapsamlar, arşiv) ve ajan kılavuzu |
| **Pano** | Bütün kasaların görev panoları tek yüzeyde: sütunlar, süzgeç, projeye ya da başlığa göre satırlar, göz at paneli, sürükle-bırak |
| **Kasalar** | Bütün kasaların grafiği ve açık notun yerel grafiği |
| **Ayarlar** | Arayüz dili, masaüstü kısayolu ve klavye kısayolları |

## Kasalar

Her kasanın bir türü vardır: **proje** (bir hedef ve bitiş koşulu), **sürekli** (sonu olmayan iş), **paylaşılan** (diğer kasaların okuduğu bilgi, ör. `Shared`: kurallar, modeller ve araçlar hakkındaki hükümler, dersler) ya da **arşiv** (bitmiş, salt okunur). Alt projeler kasanın içinde **kapsam**dır: kararlar, olgular, görevler, devir notları ve günlükler kapsamını taşır; her kapsamın kendi panosu ve geçerli devir notu vardır; bir oturum kapsamını adıyla, klasör kalıbıyla ya da varsayılan olarak seçer. Bir kasa paylaşılan kasaları başvuru yoluyla okur: paylaşılan hükümler denetime ve "yeniden yapma" listesine katılır; yerel bir hüküm paylaşılanın yerine ancak sahibin onayladığı bir istisnayla geçer.

Program her kasayı kendisi kurar (`vault_open`; penceredeki **＋ kasa** aynı işlevi çağırır):

```text
decisions/           kararlar
facts/               olgular (anahtar başına tek geçerli değer)
lessons/             dersler (her biri öğrenilen tek bir şey, bağlantılı)
handoffs/            devir notları (kapsam başına en yenisi geçerli)
logs/                gün başına bir günlük dosyası, yalnız ekleme
tasks/tasks.md       görev panosu (kapsam başına tasks/<kapsam>/tasks.md)
notes/               serbest notlar
aliases.yaml         konu takma adları
.ydbrain/vault.yaml  şema sürümü, tür, hedef, konular, paylaşılan kasalar, kapsamlar, proje klasörü, arşiv durumu, exclude
STATUS.md            açılış durumu, ilk oturumdan ya da ilk yazmadan sonra üretilir (devir notu, yeniden yapma listesi, onaylı konular, kararlar, sıradaki görevler, uyarılar)
INDEX.md             dizin, STATUS.md ile birlikte üretilir: konu başına geçerli hüküm, geçerli olgular, ders listesi
```

Gizli klasörler ve araçların doldurduğu klasörler (`node_modules`, `target`, `dist`, `build`, `__pycache__`, `venv`) hiç okunmaz. Başka klasörleri dizinden, aramadan, grafikten ve ağaçtan çıkarmak için `.ydbrain/vault.yaml` dosyasında `exclude:` altına adlarını yaz.

## Yedekleme

Ayarlar › Yedekleme › **Klasör seç…** ile herhangi bir klasörü seçersin; YDBrain bütün kasalarının imajını hemen o
klasöre yazar, sonra belirlediğin sıklıkta (saatte bir, 6 saatte bir, günde bir ya da haftada bir) kendiliğinden
yazmaya devam eder ve seçtiğin sayıda imaj saklar. Bir bulut sürücüsünün klasörünü (Google Drive, OneDrive, Dropbox,
Yandex Disk) seçersen imajları o sürücünün kendi programı yükler; ağ diski ya da USB disk seçersen imajlar bu
bilgisayarın dışında durur. YDBrain'in kendisi internete çıkmaz.

- İmaj, bütün kasaları ve her dosyanın sağlama toplamını tutan bir listeyi içeren tek bir zip'tir. Önce kurulum
  klasöründe hazırlanıp denetlenir, sonra klasöre geçici bir adla kopyalanıp yeniden adlandırılır; klasörde yarım imaj
  kalmaz. Yalnız `ydbrain-<tarih>-<saat>-<bilgisayar>.zip` adındaki dosyalar silinir; klasördeki başka dosyalara
  dokunulmaz.
- Alınamayan yedek (takılı olmayan disk, kaybolan klasör) ayarlarda kırmızıyla görünür; sessizce atlanmaz.
- Aynı sekmedeki **Geri yükle**, imajı var olan kasaların yanına yeni kasalar olarak açar; hiçbir şeyin üzerine
  yazmaz. Yeni bir bilgisayarda YDBrain'i kur, aynı klasörü seç ve en yeni imajı geri yükle.
- Otomatik yedek pencere açıkken alınır. Pencere kapalıyken de yedek almak için Windows Görev Zamanlayıcı'ya
  `ydbrain-cli.exe backup --if-due` komutunu ekle; ajanlar da aynı komutu çalıştırabilir.

## Ajanlar

`ydbrain-cli.exe mcp` MCP sunucusudur (stdio). Bağlanan ajan kılavuzu (kasaların nasıl çalıştığı ve kurallar) talimat olarak alır ve şu araçlarla çalışır: `vault_list`, `vault_info`, `vault_open`, `start`, `check`, `query`, `decide`, `fact`, `lesson`, `lesson_confirm`, `lesson_retract`, `feedback`, `walk`, `task`, `log`, `handoff`, `health`, `alias`, `vault_set`, `scope_add`, `scope_close`, `record_move_scope`, `vault_archive`, `vault_unarchive`, `practices`, `guide`. Kasanın kayıtlarına yazma işlemleri (decide, fact, lesson, task, log, handoff ve benzerleri) `start`'tan gelen oturum jetonunu ister; o arada kararlar değiştiyse reddedilir. `practices`, ajanların durum gerektirdiğinde aldığı kısa çalışma yöntemlerini sunar (Shape Up, bitiş kontrol listesi, etkili kararlar, öğrenme döngüleri).

`ydbrain-cli.exe session-start`, ajanın çalışma klasörüne bağlı kasanın durumunu oturum başında (sıkıştırmadan sonra da) veren bir kancadır; `ydbrain-cli.exe pre-compact` sıkıştırma özetinden, sahibin verdiği ama henüz kaydedilmemiş her kararı, olguyu, dersi ve görevi korumasını ister. **Kılavuz** sekmesi yaygın ajanlar için kayıt komutunu, kancaları ve talimat metnini gösterir; bağlantıyı ajan bu komutla kendisi kurar. Ajanın ilk bağlantıda kendi talimat dosyasına eklediği blok yalnız YDBrain ile nasıl çalışılacağını içerir. Kılavuz ayrıca isteğe bağlı çalışma kuralları önerir (İngilizce kod, test edilmiş tek amaçlı değişiklikler, artık dosya bırakmama, kodda yapay zekâ izi bırakmama, sade adlar ve daha fazlası): ajan bunları sana kendi dilinde gösterir ve yalnız seçtiklerini, istediğin zaman değiştirebileceğin bir beceri (skill) olarak saklar.

### Ajanlar program yolunu nerede tutar

Her ajan bağlandığında `ydbrain-cli.exe`'nin tam yolunu kendi ayarlarına yazar:

| Ajan | Bağlantı | Yolu tutan ayar dosyası |
|---|---|---|
| Claude Code | `claude mcp add ...` ve `settings.json` içindeki kancalar | `%USERPROFILE%\.claude.json`, `%USERPROFILE%\.claude\settings.json` |
| Codex | `[mcp_servers.ydbrain]` | `%USERPROFILE%\.codex\config.toml` |
| Gemini CLI | `mcpServers` | `%USERPROFILE%\.gemini\settings.json` |
| Antigravity | `agy mcp add ...` | `%USERPROFILE%\.gemini\config\mcp_config.json` |

Bu yüzden program tek bir klasörde durmalıdır (kurulum programı `%LOCALAPPDATA%\Programs\YDBrain` klasörünü kullanır, taşınabilir kopya da ilk açılışta oraya taşınmayı teklif eder); güncelleme ve geri alma da bu yolu hiç değiştirmez. YDBrain bu dosyalara yalnız tek bir durumda dokunur: bir önceki açılıştan farklı bir klasörden başlarsa yukarıdaki dosyalarda `ydbrain-cli.exe`'nin eski yolunu birebir yenisiyle değiştirir, başka hiçbir şeye dokunmaz, değiştirdiği her dosyanın kopyasını `data\backups\agent-settings\` altında saklar ve kaç dosyayı güncellediğini söyler. O sırada açık olan ajanı yeniden başlat.

## Diller

Programla gelen paketler `locales\` klasöründedir. Bir dil eklemek için `locales\en.json` dosyasını `data\locales\<kod>.json` olarak kopyala (ör. `de.json`), değerleri çevir ve `_meta` içindeki adı yaz; dil **Ayarlar › Dil** altında görünür. Eksik bir anahtar İngilizceye düşer.

## Kaynaktan derleme

1. [Git for Windows](https://git-scm.com/download/win)'u (betikler Git Bash'te çalışır), "Desktop development with C++" iş yüküyle [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/)'u ve [Rust](https://rustup.rs)'ı (kararlı sürüm, MSVC araç zinciri) kur.
2. WebAssembly hedefini ve pencere derleme araçlarını ekle:

   ```text
   rustup target add wasm32-unknown-unknown
   cargo install trunk --version 0.22.2 --locked
   cargo install wasm-bindgen-cli --version 0.2.130 --locked
   ```

   Kurulum programı için [Inno Setup 6](https://jrsoftware.org/isinfo.php)'yı da kur (`winget install JRSoftware.InnoSetup`); betik onu program klasöründe arar, başka yerdeyse `ISCC` değişkenine `ISCC.exe` yolunu yaz.

3. Depoyu indir (git clone) ve klasöründe Git Bash aç.
4. `bash tools/package.sh` paketleri indirir; pencereyi, programı (`YDBrain.exe`), ajan sunucusunu (`ydbrain-cli.exe`) ve kurulum yardımcısını derler, kurulum sihirbazını (`installer\ydbrain.iss`) oluşturur; zip'i, kurulum dosyasını ve SHA-256 dosyalarını `dist\` klasörüne yazar.

## Geliştirme

```text
bash tools/gate.sh                 # commit kapısı: JavaScript dosyası yok, pencere derlemesi, biçim, lint, bütün testler
```

Program pencereyi içine gömdüğü için kapı önce pencereyi derler; tek başına `cargo test` çalıştırmadan önce `crates/ydbrain-ui` içinde bir kez `trunk build` çalıştır. Test takımları geliştiricilerin bilgisayarında tutulur, bu depoda yer almaz; kapı hangileri varsa onları çalıştırır. Program yalnız kendi klasörünü görür: çalıştırılabilir dosyanın yanında `vaults\` ve `data\`; testler geçici bir kopyada çalışmak için `YDBRAIN_ROOT` kullanır.

## Depo düzeni

```text
crates/ydbrain-core/       kasa motoru: kayıtlar, sorgular, sıralama, not dizini, durum, sağlık, oturumlar, servis, notlar, dosyalar, taşıma, fiiller, önizleme
crates/ydbrain-host/       kurulum klasörleri, yerel saat, Windows kabuk yardımcıları (kısayollar, ileti kutuları)
crates/ydbrain-cli/        ydbrain-cli.exe: MCP sunucusu ve ajan kancaları
crates/ydbrain-app/        YDBrain.exe: pencerenin kabuğu (Tauri, WebView2)
crates/ydbrain-ui/         Rust (Leptos) ile yazılıp WebAssembly'e derlenen pencere ve stil dosyaları
crates/ydbrain-ui-model/   pencerenin DOM'dan bağımsız mantığı (komutlar, pano, grafik, geçiş, yerleşim)
crates/ydbrain-i18n/       dil paketleri: dil seçimi ve çeviri; motor, pencere ve kurulum programı ortak kullanır
crates/ydbrain-setup/      ydbrain-setup-helper.exe: kurulumun geri dönüş noktası, denetimi ve geri alması
installer/                 ydbrain.iss: kurulum sihirbazı (Inno Setup) ve Çince metinleri
ui/locales/                programla gelen dil paketleri
tools/                     commit kapısı ve paketleme
```

`vaults/` ve `data/` deponun dışında kalır.

## Lisans

MIT, bkz. [`LICENSE`](LICENSE). Üçüncü taraf bildirimleri: [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).
