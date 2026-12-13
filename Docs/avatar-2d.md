<p>
  <img align="right" src="media/guide/float.png" height="84" alt="">
  <a href="../README.md"><picture>
    <source media="(prefers-color-scheme: dark)" srcset="../apps/web/public/brand/iris-wordmark-dark.svg">
    <img src="../apps/web/public/brand/iris-wordmark-light.svg" width="144" alt="Iris">
  </picture></a>
</p>

[Документация](index.md) / [Начало](index.md#с-чего-начать) / Аватар

<a id="аватар-в-ирис-091"></a>

# <picture><source media="(prefers-color-scheme: dark)" srcset="media/guide/nav/title-avatar.dark.png"><img src="media/guide/nav/title-avatar.light.png" width="371" alt="Аватар в Ирис 0.9.1"></picture>

В [установщике для Windows](https://github.com/IRIS-AI-Project/IRIS/releases/tag/v0.9.1)
есть пиксельная 2D-Ирис. В диалоге она видна по пояс и меняет выражение лица,
пока слушает, думает и отвечает. На рабочем столе её можно перетаскивать.

## Как оставить Ирис рядом с окном

Перетащите аватар к верхнему краю окна и отпустите. Передвиньте окно —
Ирис переместится вместе с ним. В разделе **Настройки → Общение → Аватар** можно выбрать монитор
и расположение субтитров. [Как начать разговор](user-guide.md#разговор)

## Почему на некоторых снимках Ирис выглядит иначе

На части снимков в README показана 3D-модель. Для неё нужен отдельный
Unity Player с моделью и анимациями. В установщике 0.9.1 этого компонента нет.

> [!TIP]
> Если вы ищете переключатель на 3D, переустанавливать Ирис или скачивать Unity Editor не нужно. В версии 0.9.1 переключиться на 3D нельзя.

## Что потребуется для выпуска 3D

Код [проекта Unity](../apps/avatar-unity/README.md) открыт. Сама модель и часть
анимаций хранятся отдельно. Для выпуска нужно проверить условия распространения
каждого ресурса, собрать Player и проверить его вместе с приложением на Windows.
Подробнее об этом в [описании сборки](avatar-distribution.md) и
[перечне компонентов](../THIRD_PARTY_ASSETS.md).

[Как устроены движения 3D-аватара](avatar-behavior.md)
