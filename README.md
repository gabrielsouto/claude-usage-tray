# claude-usage-tray

Ícone na bandeja do Windows (perto do relógio) que mostra quanto da sua cota do Claude você já usou na janela de 5 horas, quanto ainda está disponível e quanto tempo falta para a janela resetar — sem precisar abrir o claude.ai toda hora. Pelo menu do ícone, abre também uma página local com gráficos do seu uso do Claude Code.

*(English version below.)*

![Página de gráficos de uso do claude-usage-tray](docs/screenshots/dashboard-light.png)

## O que ele faz

- O anel externo mostra o consumo da janela de 5 horas. Ele se preenche conforme o uso e muda de verde para amarelo e depois para vermelho nos limites configurados. Um anel todo cinza indica erro de conexão ou autenticação.
- O símbolo no centro mostra o ritmo semanal. O **círculo verde** indica que o consumo está no ritmo ou abaixo dele. O **triângulo amarelo** indica que o consumo está acima do ritmo, mas ainda dentro da meta do dia. O **X vermelho** indica que o consumo passou da meta. Sem dados de ritmo ou com `icon_pace_dot` desativado, o centro fica vazio e o anel mantém a espessura original.

  ![Círculo verde, triângulo amarelo, X vermelho e anel cinza sem símbolo](docs/screenshots/icon-states.png)

  *Nos três primeiros exemplos, o anel mostra o mesmo consumo de 52%. Apenas o ritmo semanal muda. O último exemplo mostra um erro de consulta.*

- Tooltip ao passar o mouse: `5h: 34% usado · reseta 16:00 (2h13)`, o uso semanal com o ritmo e a meta do dia (`7d: 44% usado · ritmo 47% · meta hoje 57%`) e quanto você está do ritmo e da meta (`▼ 3 pts abaixo do ritmo · 13 livres hoje`).
- Ritmo semanal: a cota de 7 dias dividida igualmente dá ~14,3% por dia. **Ritmo** é quanto você teria usado *até agora* gastando por igual (sobe continuamente, ~0,6 ponto por hora); **meta hoje** é quanto você pode ter usado até o *fim do dia* — os dias começam no horário do reset semanal informado pela API (ex.: 02:00 para um reset domingo 02:00).
- Notificações do Windows ao cruzar limiares de uso (padrão: 50%, 80% e 95%) e quando uma nova janela de 5h começa.
- Menu (clique direito no ícone): atualizar agora, ver gráficos de uso, abrir a página de uso do claude.ai, abrir as configurações, sair.
- Gráficos de uso do Claude Code numa página local (veja abaixo).
- Interface em português ou inglês (detecta o idioma do Windows automaticamente).

## Gráficos de uso

Clique com o botão direito no ícone e escolha **Ver gráficos de uso**. O app lê as transcrições que o Claude Code salva em `%USERPROFILE%\.claude\projects`, gera a página `%APPDATA%\claude-usage-tray\usage.html` e a abre no navegador. Nada é enviado para fora, e a página funciona offline.

- **Resumo:** custo estimado pelo preço da API, mensagens, sessões e tokens (saída, entrada + escrita de cache, leitura de cache).
- **Por dia**, empilhado por modelo, com a opção de ver como tabela.
- **Por hora do dia**, no horário local.
- **Por modelo**, **por projeto** (a pasta de trabalho de cada sessão) e as **maiores sessões**.
- **Filtros** de período (hoje, 7, 30 e 90 dias, tudo), de modelo e de métrica (custo, tokens de saída, todos os tokens). Passe o mouse sobre as barras para ver os detalhes.
- Segue o tema claro ou escuro do Windows.

![Gráficos por projeto e maiores sessões, no tema escuro](docs/screenshots/dashboard-dark.png)

*As imagens usam dados fictícios.*

O custo é quanto o uso custaria pela API, não o que você paga na assinatura. Sessões do Cowork e do claude.ai não aparecem, porque não ficam salvas no computador. A primeira leitura pode levar alguns segundos; depois, o app guarda um cache em `%APPDATA%\claude-usage-tray\history-cache.json` e só relê os arquivos que mudaram.

Para gerar a página sem abrir a bandeja:

```
claude-usage-tray.exe --dashboard
```

Com `--no-open`, o app só grava o arquivo, sem abrir o navegador.

## Como ele obtém os dados

O app tenta duas fontes, nesta ordem:

1. **Credenciais do Claude Code** (`%USERPROFILE%\.claude\.credentials.json`): usa o token local do Claude Code para consultar o mesmo endpoint que alimenta o comando `/usage`. Não requer nenhuma configuração — basta ter o Claude Code instalado e logado. O token do Claude Code expira com frequência (ele só se renova quando o próprio Claude Code faz uma requisição), então o app renova o token sozinho usando o `refreshToken` e guarda a cópia renovada em `%APPDATA%\claude-usage-tray\token-cache.json` — o arquivo do Claude Code nunca é modificado.
2. **Cookie do claude.ai** (fallback): se você não usa o Claude Code, copie o cookie `sessionKey` do navegador (F12 → Application → Cookies → `https://claude.ai` → `sessionKey`) e cole no campo `session_cookie` das configurações. O cookie expira de tempos em tempos e precisa ser atualizado.

O token/cookie nunca sai da sua máquina: as únicas requisições feitas são para `api.anthropic.com` e `claude.ai`.

> **Aviso:** esses endpoints não são oficialmente documentados pela Anthropic e podem mudar sem aviso. O parser é defensivo, mas se algo quebrar, abra uma issue.

## Instalação

### Opção 1 — binário pronto

Baixe o `claude-usage-tray.exe` da página de [Releases](../../releases) e execute. Não precisa de instalador.

### Opção 2 — compilar do código

Requer [Rust](https://rustup.rs/):

```
cargo build --release
```

O executável fica em `target\release\claude-usage-tray.exe`.

### Iniciar com o Windows

Pressione `Win+R`, digite `shell:startup`, Enter — e coloque um atalho do `claude-usage-tray.exe` na pasta que abrir.

## Configuração

O arquivo `config.json` fica em `%APPDATA%\claude-usage-tray\` (criado na primeira execução; acessível pelo menu do ícone → Abrir configurações). Reinicie o app após editar.

| Campo | Padrão | Descrição |
|---|---|---|
| `language` | `"auto"` | `"pt"`, `"en"` ou `"auto"` (idioma do Windows) |
| `poll_interval_secs` | `180` | Intervalo entre consultas, em segundos (mínimo 60; abaixo de 180 pode causar HTTP 429) |
| `notify_thresholds` | `[50, 80, 95]` | Notifica ao cruzar cada percentual de uso |
| `notify_on_reset` | `true` | Notifica quando uma nova janela de 5h começa |
| `icon_yellow_at` | `60` | Percentual em que o ícone fica amarelo |
| `icon_red_at` | `85` | Percentual em que o ícone fica vermelho |
| `icon_pace_dot` | `true` | Mostra o símbolo de ritmo semanal no centro do ícone |
| `credentials_path` | `null` | Caminho alternativo para o `.credentials.json` do Claude Code |
| `session_cookie` | `null` | Cookie `sessionKey` do claude.ai (fallback) |
| `claude_user_agent` | `"claude-code/2.0.0"` | User-Agent enviado ao endpoint de uso |
| `oauth_token_url` | `"https://platform.claude.com/v1/oauth/token"` | Endpoint de renovação do token (configurável porque a Anthropic já mudou esse domínio) |

## Solução de problemas

- **Ícone cinza com "credentials (...)" no tooltip** — o Claude Code não está instalado/logado nesta máquina. Configure o `session_cookie` ou instale o Claude Code.
- **"token expired and refresh failed"** — a renovação automática não passou (a Anthropic pode bloquear requisições que não vêm de navegador). Configure o `session_cookie`, que é a alternativa que não depende do Claude Code, ou abra o Claude Code uma vez.
- **HTTP 429** — a Anthropic limitou as consultas de uso por um tempo; não é a sua cota do Claude. O app espera sozinho (5, 10, 20 e depois 30 minutos, ou mais se o servidor pedir) e, enquanto isso, mostra o último valor lido e o horário da próxima tentativa. "Atualizar agora" não consulta antes desse horário. Se acontecer com frequência, aumente o `poll_interval_secs`.
- **HTTP 401/403** — token ou cookie expirado/inválido.
- As notificações aparecem com o nome "Windows PowerShell" — é uma limitação de apps sem instalador registrado no Windows.

---

## English

Windows tray app that shows how much of your Claude 5-hour usage window you've used, how much is left, and when the window resets — so you don't have to keep opening claude.ai/settings/usage. It also tracks your weekly pace: the 7-day quota spread evenly is ~14.3% per day, and the tooltip shows both the continuous pace (what you'd have used by now) and today's target (what you may have used by the end of the current day, days starting at the weekly reset's time of day). A dot in the middle of the ring is green below pace, yellow above pace but within today's target, red past today's target.

**Data sources** (tried in order): Claude Code's local credentials (`%USERPROFILE%\.claude\.credentials.json`, same endpoint as the `/usage` command — zero config), or your claude.ai `sessionKey` cookie as a fallback (DevTools → Application → Cookies). Your token/cookie never leaves your machine; the only requests go to `api.anthropic.com` and `claude.ai`. These endpoints are not officially documented and may change.

**Usage charts:** tray menu → *Show usage charts* builds a local, offline HTML page (`%APPDATA%\claude-usage-tray\usage.html`) from Claude Code's transcripts in `%USERPROFILE%\.claude\projects`: usage by day (stacked by model), hour of day, model, project and session, with an estimated cost at API prices, and filters for period, model and metric. It follows the Windows light/dark theme; the screenshots above use made-up data. The cost is what the usage would cost on the API, not what your plan charges, and Cowork and claude.ai sessions are not included because they are not saved locally. Also available as `claude-usage-tray.exe --dashboard` (add `--no-open` to only write the file).

**Install:** grab `claude-usage-tray.exe` from [Releases](../../releases), or build with `cargo build --release`. To start with Windows, drop a shortcut into `shell:startup`.

**Configure:** `%APPDATA%\claude-usage-tray\config.json` (see the table above — field names are self-explanatory). Restart the app after editing.

**HTTP 429:** Anthropic is limiting usage lookups for a while; it is not your Claude quota. The app backs off by itself (5, 10, 20, then 30 minutes, or longer if the server asks), keeps showing the last reading and tells you when it will try again. If it happens often, raise `poll_interval_secs`.

## Licença / License

[MIT](LICENSE)
