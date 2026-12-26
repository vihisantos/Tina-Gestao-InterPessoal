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
  vírgula anterior e com determinante (artigo/contração, demonstrativo,
  possessivo/quantificador), numeral da classe fechada ou "e" em pilha de
  adjetivos como token imediatamente anterior também é lido como adjetivo
  ("conforme suas/essas/todas/duas mas listas"). A guarda olha só esse token
  imediato, sem varrer adjetivos intervenientes para trás.
  A vírgula anterior preserva o contraste genuíno ("não as suas, mas as
  minhas fotos", "não todas, mas algumas fotos" e "não é, mas analisa
  imagens" continuam fechando o positivo).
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
incerteza declarada. Resta um resíduo ambíguo nomeado: como a guarda olha
só o token imediatamente anterior ao "mas" sem acento, sem varrer para trás,
segue lido como contraste, como antes deste recorte, e pode encerrar o
alcance da negação todo "mas" sem acento e sem vírgula anterior cujo token
imediato não seja determinante, numeral da classe fechada ou "e" de pilha.
Isso inclui o "mas" nu sem determinante ("conforme mas listas"); a pilha de
adjetivos sem "e" depois de determinante ou numeral, em que o adjetivo
interveniente é o token imediato ("Não, conforme suas novas mas listas de
relatórios, analisa imagens", e o mesmo com "essas novas", "todas novas",
"duas novas" ou "as novas" antes de "mas listas"); e o numeral fora da
classe fechada, como algarismo ("conforme 2 mas listas") ou ordinal além de
terceiro ("conforme quartas mas listas"). Só a grafia acentuada "más" ou o
token imediato coberto acima desambiguam. A issue #172 segue aberta também
para esse resíduo.
