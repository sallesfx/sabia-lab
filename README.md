# Sabiá-Lab

Aplicação web pessoal, leve e open-source em **Rust** pensada para rodar via **Docker** sobre pastas de cursos armazenadas localmente, em modo estritamente **somente leitura** (`:ro`).

## Recursos principais

- **Scanner somente leitura com ordenação natural:** organiza automaticamente pastas de cursos, módulos e aulas (`01 - ...`, `02 - ...`, `10 - ...`), sem nunca alterar ou apagar seus arquivos originais.
- **Streaming HTTP Range nativo:** suporte completo a `206 Partial Content` e busca instantânea (`seek`) em arquivos `.mp4`, `.mkv`, `.webm`, `.mov` e `.m4v`, com proteção contra *Path Traversal*.
- **Legendas e PDFs integrados:** detecta legendas `.vtt` e `.srt` (convertendo `.srt` para `WEBVTT` dinamicamente com fallback UTF-8/ISO-8859-1) e associa materiais `.pdf` por aula, módulo ou curso, com visualizador embutido e download direto.
- **Progresso persistente em SQLite (WAL):** salva posição exata do vídeo, conclusão de aulas, histórico de último acesso ("Continuar de onde parou") e anotações sincronizadas por timestamp.
- **Anotações com timestamp + Exportação `.md`:** crie notas vinculadas ao minuto atual do player, clique no timestamp para saltar no vídeo, edite ou exporte em Markdown.
- **Design Editorial Dark + PWA:** interface responsiva inspirada no **Sabiá-Lab Editorial Focus** com suporte instalável via `manifest.webmanifest` e Service Worker.
- **Navegação livre:** todos os módulos e aulas ficam sempre acessíveis sem bloqueios artificiais.

---

## Organização esperada das pastas (`COURSES_DIR`)

```text
/courses/
├── 01 - Rust na Prática/
│   ├── 00 - Boas Vindas.mp4                 # Vídeos na raiz viram "Módulo Principal"
│   ├── 00 - Boas Vindas.srt                 # Legenda associada automaticamente
│   ├── Plano_de_Estudos.pdf                 # PDF geral do curso
│   ├── 01 - Fundamentos/
│   │   ├── 01 - Ownership.mp4
│   │   ├── 01 - Ownership.pt-BR.vtt
│   │   ├── 01 - Ownership - Slides.pdf      # PDF vinculado à aula
│   │   ├── 02 - Borrowing.mp4
│   │   └── Resumo_Modulo_01.pdf             # PDF compartilhado no módulo
│   └── 02 - Concorrência/
│       └── 01 - Async com Tokio.mp4
└── 02 - Arquitetura de Software/
    └── ...
```

---

## Executando com Docker Compose (recomendado)

1. Copie o arquivo de exemplo e ajuste o caminho dos seus cursos no host:

   ```bash
   cp .env.example .env
   ```

   Edite `HOST_COURSES_DIR` no `.env`, por exemplo:

   ```env
   HOST_COURSES_DIR=/home/seu-usuario/Cursos
   SABIA_PORT=8080
   ```

2. Suba o serviço:

   ```bash
   docker compose up -d --build
   ```

3. Acesse `http://localhost:8080`.

A pasta `HOST_COURSES_DIR` é montada em `/courses:ro` (somente leitura) e o banco SQLite `sabia-lab.db` fica persistido no volume `sabia_lab_data` em `/app/data`.

---

## Executando localmente (desenvolvimento)

Pré-requisito: Rust toolchain (`cargo` / `rustc`) e compilador C (`gcc`/`cc`) para compilar o `rusqlite` com SQLite embutido (`bundled`).

```bash
cp .env.example .env
COURSES_DIR=/caminho/dos/cursos DATA_DIR=./data WEB_DIR=./web cargo run
```

Para executar a suíte de testes:

```bash
cargo test
```

---

## Variáveis de ambiente

| Variável          | Padrão         | Descrição                                                   |
| ----------------- | -------------- | ----------------------------------------------------------- |
| `SABIA_BIND_ADDR` | `0.0.0.0:8080` | Endereço e porta TCP do servidor HTTP |
| `COURSES_DIR` | `/courses` | Diretório raiz onde ficam as pastas dos cursos |
| `DATA_DIR` | `/app/data` | Diretório onde é salvo `sabia-lab.db` e `transcode_cache/` |
| `WEB_DIR` | `./web` | Diretório com os arquivos estáticos do frontend |
| `SABIA_TRANSCODE_CACHE_MB` | `1024` | Limite LRU em MB para cache de áudio M4A e segmentos HLS |
| `SABIA_TRANSCODE_THREADS` | `2` | Threads por processo `ffmpeg` (`1..=8`) para controle térmico |

---

## Endpoints da API REST

- `GET /api/health` — status da aplicação e resumo do último scan
- `GET /api/library` — biblioteca completa, estatísticas, percentuais e card "Continuar de onde parou"
- `GET /api/courses/:course_id` — detalhes do curso, módulos, aulas, legendas e materiais
- `POST /api/rescan` — re-escaneia `COURSES_DIR` em modo somente leitura
- `PUT /api/progress` — salva `position_seconds` e `duration_seconds` da aula
- `POST /api/progress/complete` — marca aula como concluída/pendente e retorna `next_lesson_id`
- `GET /api/lessons/:lesson_id/notes` — lista anotações da aula ordenadas por timestamp
- `POST /api/lessons/:lesson_id/notes` — cria anotação vinculada a um timestamp
- `GET /api/courses/:course_id/notes` — lista todas as anotações de um curso
- `PUT /api/notes/:id` — atualiza conteúdo/timestamp de uma anotação
- `DELETE /api/notes/:id` — remove uma anotação
- `GET /api/lessons/:lesson_id/media` — inspeciona duração e resolução reais via `ffprobe`
- `GET /api/stream/:lesson_id` — streaming com `Range: bytes=...` (`Original`, `audio`) ou fMP4 sob demanda (`720p`, `480p`, `360p` com `?quality=` e `?start=`)
- `GET /api/hls/:lesson_id/:quality/index.m3u8` — playlist HLS adaptativa sob demanda (iOS Safari)
- `GET /api/hls/:lesson_id/:quality/:start_bucket/:segment` — segmento `.ts` da sessão HLS em cache
- `GET /api/subtitles/:subtitle_id` — serve legenda em `WEBVTT` (suporta `?offset=` para streams transcodificados)
- `GET /api/materials/:material_id` — serve PDF inline (ou `attachment` com `?download=1`)

### Economia de dados móveis (4G/5G via Tailscale)

Cada dispositivo salva suas próprias preferências no `localStorage` (`Original`, `720p`, `480p`, `360p` ou `Somente Áudio`), sem alterar a qualidade escolhida no desktop na fibra. Quando **Economia de Dados** está ativa, o player usa `preload="none"` para evitar downloads antecipados antes do play. Se `ffmpeg` não estiver disponível no ambiente local, a interface mantém automaticamente o streaming direto `Original` (zero uso de CPU).

---

## Atalhos de teclado (desktop)

| Atalho            | Ação                                          |
| ----------------- | --------------------------------------------- |
| `Espaço`          | Play / Pause                                  |
| `←` / `→`         | Voltar ou avançar 5 segundos                  |
| `J` / `L`         | Voltar ou avançar 10 segundos                 |
| `M`               | Silenciar / ativar áudio                      |
| `F`               | Alternar tela cheia                           |
| `N`               | Focar nova anotação capturando o tempo atual  |
| `Ctrl+K` / `⌘K`   | Focar campo de busca                          |
| `?`               | Exibir modal de atalhos                       |
| `Esc`             | Fechar modais ou gaveta da ementa             |
