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
  listas"). A pilha de adjetivos sem "e" final também fecha: até três
  adjetivos plurais intervenientes de pelo menos quatro letras, terminados
  em "-as", "-es" ou "-is", com um "e" opcional entre eles, ancorados em
  determinante ou numeral, sem vírgula na janela e seguidos de substantivo
  plural aceito pela heurística de conteúdo: pelo menos quatro letras,
  terminado em "-s" mas não em "-os" e sem morfologia adjetival,
  participial ou verbal ("conforme suas novas mas listas", e
  o mesmo com "essas novas", "todas novas", "duas novas", "as novas",
  "suas novas antigas", "suas novas e antigas" ou "suas novas
  recentes antigas" (com um "e" opcional entre os três) antes de
  "mas listas").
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
mais de três adjetivos intervenientes ("conforme suas novas recentes
antigas atuais mas listas"); a pilha seguida de substantivo singular ("conforme
suas novas mas lista"); e o numeral em forma mista alfanumérica
("conforme 2a mas listas"). A condição da pilha é morfológica e exata, e
o que fica fora dela segue contraste pelo mesmo motivo: adjetivo
interveniente com menos de quatro letras ou fora das terminações
"-as"/"-es"/"-is", como "-ns" ("conforme suas comuns mas listas") ou
masculino plural em "-os" ("conforme seus novos mas listas"); e
substantivo seguinte terminado em "-os", mesmo feminino plural
("conforme suas novas mas fotos", "conforme suas novas mas relatórios"),
com menos de quatro letras ("conforme suas novas mas pés") ou com
morfologia adjetival, participial ou verbal que a heurística de conteúdo
rejeita ("conforme suas novas mas analisadas listas"). Há também um custo
nomeado, mais largo que o exemplo da pilha: todo contraste elíptico sem
vírgula em que o "mas" cai num contexto coberto acima vira falso negativo
seguro, com incerteza declarada. Isso inclui a pilha com substantivo no
lugar do adjetivo interveniente ("não analisa as novas mas imagens",
lido como "as novas más imagens"; "não analisa suas listas mas imagens";
"não analisa as novas recentes antigas mas imagens")
e o token imediato determinante ou numeral, mesmo quando o token é
substantivo ou algarismo ("não 2 mas 3 imagens", "não quartas mas
quintas imagens", "não analisa quartos mas imagens"); com vírgula
anterior ou verbo depois do "mas", o contraste segue fechando o
positivo. Só a grafia acentuada "más" ou os contextos cobertos acima
desambiguam. A issue #172 segue aberta também para esse resíduo.
