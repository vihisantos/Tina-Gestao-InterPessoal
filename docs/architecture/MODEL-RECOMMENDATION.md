# Recomendação de modelo por sinais textuais

A recomendação de modelo do funcionário (`src/infra/agent_model_profile.rs`)
interpreta as responsabilidades declaradas em pt-BR de forma determinística,
sem chamar provedor externo. Negação explícita nunca é invertida por um
inciso: quando o texto nega a necessidade visual, o resultado é o tier padrão
com incerteza declarada, sem sinal visual afirmado contra o texto.

## Homógrafos tratados

- **"más" × "mas"**: o adjetivo plural feminino de mau ("más condições de
  trabalho") tem grafia acentuada distinta do conectivo de contraste "mas".
  A normalização preserva essa distinção com um marcador interno, para o
  adjetivo não encerrar o alcance da negação. O "mas" sem acento depois de
  artigo ou de "e" em pilha de adjetivos também é lido como adjetivo; nos
  demais contextos vale o contraste genuíno ("não as suas, mas as minhas
  fotos" continua fechando o positivo).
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
-om/-au/-eu e agora -u). É sempre direção segura: incerteza declarada, nunca
inversão da negação.
