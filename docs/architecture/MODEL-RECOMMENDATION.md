# Recomendação de modelo por sinais textuais

A recomendação de modelo do funcionário (`src/infra/agent_model_profile.rs`)
interpreta as responsabilidades declaradas em pt-BR de forma determinística,
sem chamar provedor externo. Nos casos cobertos abaixo, quando o texto nega
a necessidade visual, o resultado é o tier padrão com incerteza declarada,
sem sinal visual afirmado contra o texto; os resíduos não cobertos estão
nomeados em "Limites conhecidos".

## Homógrafos tratados

- **"más" × "mas"**: o adjetivo plural feminino de mau ("más condições de
  trabalho") tem grafia acentuada distinta do conectivo de contraste "mas".
  A normalização preserva essa distinção com um marcador interno, para o
  adjetivo não encerrar o alcance da negação. O "mas" sem acento, sem
  vírgula anterior, também é lido como adjetivo quando o token
  imediatamente anterior é determinante (artigo/contração, demonstrativo,
  possessivo/quantificador), numeral ou "e" em pilha de adjetivos
  ("conforme suas/essas/todas/duas mas listas"). Numeral inclui a classe
  fechada por extenso, algarismo puro com indicador ordinal opcional
  ("conforme 2 mas listas", "conforme 2ª mas listas") e ordinais além de
  terceiro ("conforme quartas mas listas", "conforme décimas mas
  listas"). A pilha de adjetivos sem "e" final também fecha: até dois
  adjetivos plurais intervenientes, com um "e" opcional entre eles,
  ancorados em determinante ou numeral, sem vírgula na janela e seguidos
  de substantivo plural de conteúdo ("conforme suas novas mas listas", e
  o mesmo com "essas novas", "todas novas", "duas novas", "as novas",
  "suas novas antigas" ou "suas novas e antigas" antes de "mas listas").
  A vírgula anterior preserva o contraste genuíno ("não as suas, mas as
  minhas fotos", "não todas, mas algumas fotos", "não 2, mas 3 imagens" e
  "não é, mas analisa imagens" continuam fechando o positivo), e o
  contraste sem vírgula com verbo depois do "mas" também segue contraste
  ("não analisa as listas mas analisa imagens").
- **Adjetivo pré-posto em -u** ("o cru sistema de fotos"): a terminação -u
  entra na transparência adjetival da varredura de determinante, como já
  ocorria com -e/-o/-or/-el/-om/-au/-eu. O custo é o sujeito com artigo em
  -u ("o peru revisa relatórios") virar falso negativo seguro, com incerteza
  declarada e nenhum sinal visual afirmado.

## Limites conhecidos

Este recorte fecha apenas os limites F16 registrados na issue #172. Seguem
abertos na mesma issue, para o desenho de cabeça verbal: a restauração dos
guardas de predicado retomado (complementos 2/3 e sonda P10), a classe
inteira do fragmento nu sem determinante e a restauração dos sujeitos com
artigo que hoje viram falso negativo seguro (-a, -or/-nte/-o, -ão/-el/-is,
-om/-au/-eu e agora -u). Esses resíduos conhecidos são direção segura, com
incerteza declarada. Resta um resíduo ambíguo nomeado do "mas" sem acento:
fora dos contextos cobertos acima, ele segue lido como contraste, como
antes deste recorte, e pode encerrar o alcance da negação. Isso inclui o
"mas" nu sem âncora ("conforme mas listas"); a pilha sem determinante ou
numeral que a ancore ("conforme novas antigas mas listas"); a pilha com
mais de dois adjetivos intervenientes ("conforme suas novas recentes
antigas mas listas"); a pilha seguida de substantivo singular ("conforme
suas novas mas lista"); e o numeral em forma mista alfanumérica
("conforme 2a mas listas"). Há também um custo nomeado da pilha: a
morfologia não separa adjetivo interveniente de substantivo feminino
plural, então o contraste elíptico sem vírgula com substantivo plural
depois do "mas" ("não analisa as novas mas imagens", lido como "as novas
más imagens") vira falso negativo seguro, com incerteza declarada; com
vírgula anterior ou verbo depois do "mas", o contraste segue fechando o
positivo. Só a grafia acentuada "más" ou os contextos cobertos acima
desambiguam. A issue #172 segue aberta também para esse resíduo.
