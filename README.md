# Skavurska

Compartilhamento de tela para até quatro amigos, com som do jogo, chat e várias transmissões ao mesmo tempo. Aplicativo nativo para Windows, escrito em Rust; quem recebe o convite também pode entrar pelo navegador.

## Baixar

- [**Instalador**](../../releases/latest/download/Skavurska-Setup.msi): cria o atalho no menu Iniciar e inclui a desinstalação.
- [**Executável**](../../releases/latest/download/Skavurska.exe): abre direto, sem instalar.

Requer Windows 10 ou 11 de 64 bits, Direct3D 11 e, para transmitir, uma placa com codificador H.264. O executável não é assinado, então o Windows pode mostrar um aviso na primeira vez.

## O que tem

- Vídeo H.264 pela placa de vídeo, até 1080p, acompanhando a taxa do monitor (30 a 360 fps)
- Taxa de bits que se ajusta à internet, de 2,5 a 80 Mbps
- Tela inteira ou uma janela
- Volume por pessoa, com as vozes até 200%, e escolha de programas que ficam sem som
- Conversa por voz, com ou sem cancelamento de eco e ruído, e perfil com foto; os dois são opcionais
- Chat
- Overlay
- Estatísticas
- Atualização automática pelas versões publicadas aqui
- Salas com senha e cifra de ponta a ponta entre cada convidado e quem criou a sala

## Usar

1. Abra o Skavurska, escolha apelido e senha e crie a sala.
2. Copie o convite e mande para os amigos. A senha vai à parte.
3. Eles colam o convite em **Via convite** ou abrem o endereço no Chrome ou Edge.

A sala existe enquanto quem a criou estiver com o programa aberto.

### Overlay

Durante o jogo, as mensagens aparecem por cima e os cliques passam direto. **Shift + a tecla abaixo do Esc** (`` ` `` ou `'`, conforme o teclado) abre o modo de edição para escrever, mover pelo topo e esticar pelas bordas; Esc volta ao jogo. O botão do controle, no alto da sala, liga e desliga.

O overlay é uma janela comum do Windows: não entra no processo do jogo. Por isso, não aparece sobre jogos em tela cheia exclusiva; use janela sem bordas. Quem assiste à sua tela não o vê.

## Como funciona

```
captura → HDR → NV12 → H.264 ─┐                    ┌─ decodificador → janela
som do programa → Opus ───────┤ rede (cifrada) ────┤
chat ─────────────────────────┘                    └─ navegador (WebCodecs)
```

| Pasta | O que faz |
| --- | --- |
| `src/media` | Captura, conversão de cores, codificação, decodificação e som |
| `src/net` | Sala, senha, cifra, túnel, caminho direto, perdas e taxa de bits |
| `src/app` | Janela, telas, chat e sessão |
| `web` | Página do convidado; `web/crypt` é a mesma cifra em WebAssembly |

Quem cria a sala repassa tudo. O convite passa por um [Quick Tunnel](https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/do-more-with-tunnels/trycloudflare/) da Cloudflare, sem abrir portas no roteador. Quando dá, o aplicativo troca para um caminho UDP direto, descoberto com servidores STUN da Cloudflare e do Google; nesse caso o convidado e quem criou a sala veem o IP um do outro. O endereço só aparece depois que responde de fora, e uma queda refaz o túnel com pausas crescentes.

A senha é conferida com SPAKE2 junto com a chave secreta do convite, que fica depois do `#` e não é enviada ao servidor. As mensagens usam ChaCha20-Poly1305. Quem criou a sala consegue ler o que repassa. A página do navegador é entregue pelo túnel, portanto quem entra por ela confia também na Cloudflare.

### Limites

Quick Tunnels são gratuitos, sem garantia de disponibilidade, e limitados por endereço. O envio de quem criou a sala cresce com cada pessoa assistindo; passar de quatro pediria um servidor de repasse próprio.

## Compilar

Rust (MSVC x64) com o alvo `wasm32-unknown-unknown` e o SDK do Windows:

```powershell
rustup target add wasm32-unknown-unknown
.\build.ps1 -Msi
```

O script baixa o `cloudflared` e o WiX em versões fixadas, confere o SHA-256 dos dois e deixa o executável e o instalador em `dist`. Sem `-Msi`, gera só o executável.

## Créditos

Emoticons genéricos obtidos da [coleção de bernzrdo](https://github.com/bernzrdo/msn-emoticons). As imagens ficam no aplicativo e não fazem parte da licença MIT do código.

## Licença

Código sob a licença MIT. As fontes, o `cloudflared` e o processador de voz têm donos próprios; as licenças estão em `assets`.
