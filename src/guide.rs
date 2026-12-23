//! Pestaña «Indicadores»: guía de referencia que explica qué es cada indicador,
//! cómo se calcula, cómo interpretarlo y con qué color se dibuja en la gráfica.
//!
//! Los colores se toman de la paleta del tema activo para que la guía y la
//! leyenda de la gráfica no puedan desincronizarse.

use eframe::egui::{self, Color32, RichText, Stroke, Ui};

use crate::theme::Palette;

/// Identificador de color de un indicador dentro de la paleta del tema.
#[derive(Debug, Clone, Copy)]
enum Swatch {
    Sma20,
    Sma50,
    Sma200,
    Ema20,
    Ema50,
    Bollinger,
    Vwap,
    VolumeMa,
    Rsi,
    Macd,
    Signal,
    StochK,
    StochD,
    Atr,
    Guide,
    Subtle,
    Bull,
    Bear,
}

impl Swatch {
    fn color(self, pal: &Palette) -> Color32 {
        match self {
            Self::Sma20 => pal.sma20,
            Self::Sma50 => pal.sma50,
            Self::Sma200 => pal.sma200,
            Self::Ema20 => pal.ema20,
            Self::Ema50 => pal.ema50,
            Self::Bollinger => pal.bollinger,
            Self::Vwap => pal.vwap,
            Self::VolumeMa => pal.volume_ma,
            Self::Rsi => pal.rsi,
            Self::Macd => pal.macd,
            Self::Signal => pal.signal,
            Self::StochK => pal.stoch_k,
            Self::StochD => pal.stoch_d,
            Self::Atr => pal.atr,
            Self::Guide => pal.guide,
            Self::Subtle => pal.subtle,
            Self::Bull => pal.bull,
            Self::Bear => pal.bear,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Badge {
    Line(Swatch),
    Dashed(Swatch),
    Bar(Swatch),
}

struct Doc {
    name: &'static str,
    category: &'static str,
    badges: &'static [Badge],
    summary: &'static str,
    how: &'static str,
    reading: &'static str,
    caution: &'static str,
}

const DOCS: &[Doc] = &[
    // ---------------------------------------------------------------- precio ----
    Doc {
        name: "SMA 20 / 50 / 200",
        category: "Media móvil sobre el precio",
        badges: &[
            Badge::Line(Swatch::Sma20),
            Badge::Line(Swatch::Sma50),
            Badge::Line(Swatch::Sma200),
        ],
        summary: "Media aritmética de los últimos 20, 50 o 200 cierres. Suaviza el ruido y muestra la dirección de la tendencia.",
        how: "SMA = (Cierre₁ + Cierre₂ + … + Cierreₙ) / n, con n = 20, 50 o 200. Cada vela nueva entra en la media y la más antigua sale, así que la línea se recalcula vela a vela.",
        reading: "Precio por encima de una SMA y SMA con pendiente positiva → sesgo alcista; al revés, bajista. El cruce de una media corta (SMA 20) por encima de una larga (SMA 50 o 200) se conoce como «cruce dorado» y suele leerse como señal alcista; el cruce inverso es el «cruce de la muerte». En tendencias, las medias también actúan como soporte o resistencia dinámicos.",
        caution: "Son indicadores retrasados: reaccionan después de que el precio se mueva. La SMA 200 necesita al menos 200 velas cargadas para empezar a dibujarse; con rangos cortos puede no aparecer.",
    },
    Doc {
        name: "EMA 20 / 50",
        category: "Media móvil exponencial sobre el precio",
        badges: &[Badge::Line(Swatch::Ema20), Badge::Line(Swatch::Ema50)],
        summary: "Media ponderada que da más peso a los cierres recientes, por lo que gira antes que la SMA.",
        how: "EMA = (Cierre − EMA anterior) × k + EMA anterior, con k = 2 / (n + 1). Para n = 20, k ≈ 0,095; para n = 50, k ≈ 0,039. Las primeras n observaciones se resumen en una SMA que sirve de semilla.",
        reading: "Se usa igual que la SMA (dirección de tendencia, cruces y soportes/resistencias dinámicos), pero al reaccionar más rápido responde antes a los giros y también genera más señales falsas en mercados laterales. Un cruce EMA 20 sobre EMA 50 suele anticiparse al de las SMA equivalentes.",
        caution: "Al estar más cerca del precio que su SMA equivalente, es más sensible a movimientos puntuales y a huecos de apertura.",
    },
    Doc {
        name: "Bandas de Bollinger (20, 2)",
        category: "Volatilidad sobre el precio",
        badges: &[Badge::Line(Swatch::Bollinger), Badge::Dashed(Swatch::Bollinger)],
        summary: "Tres líneas alrededor del precio: una media de 20 cierres (línea discontinua) y dos bandas situadas a ±2 desviaciones típicas de esa media.",
        how: "Banda media = SMA(20) de los cierres. Desviación típica σ = raíz de la media de las diferencias al cuadrado respecto a esa SMA (desviación poblacional). Banda superior = SMA + 2σ; banda inferior = SMA − 2σ.",
        reading: "Las bandas se ensanchan cuando aumenta la volatilidad y se estrechan (cuello de botella o «squeeze») cuando cae, lo que suele preceder a movimientos amplios. En rangos laterales el precio tiende a rebotar entre las bandas; en rupturas fuertes, cerrar por encima de la banda superior o por debajo de la inferior indica impulso, no necesariamente que vaya a girar. Un «walking the bands» (velas seguidas tocando una banda) describe una tendencia muy fuerte.",
        caution: "Estadísticamente, en una distribución normal cerca del 95 % de los cierres quedan dentro de ±2σ, pero los precios no siguen una distribución normal y las bandas no son señales de compra o venta por sí solas.",
    },
    Doc {
        name: "VWAP",
        category: "Precio medio ponderado por volumen",
        badges: &[Badge::Line(Swatch::Vwap)],
        summary: "Precio medio de todos los intercambios ponderado por el volumen de cada vela. Es la referencia habitual de los inversores institucionales en intradía.",
        how: "Precio típico = (Máximo + Mínimo + Cierre) / 3. VWAP = Σ(Precio típico × Volumen) / Σ(Volumen), acumulado desde la primera vela cargada hasta la actual.",
        reading: "Si el precio está por encima del VWAP, la media de los compradores del periodo está en ganancia (sesgo comprador); si está por debajo, ocurre lo contrario. Muchos operadores lo usan como nivel de referencia: compran cerca del VWAP en tendencias alcistas o venden en los rebotes hacia él en tendencias bajistas.",
        caution: "Aquí el VWAP se reinicia en la primera vela del rango que cargas, no en la apertura de la sesión bursátil. En velas diarias o semanales acumula todo el rango (puede quedar muy lejos del precio reciente); resulta más útil en temporalidades intradía.",
    },
    // --------------------------------------------------------------- volumen ----
    Doc {
        name: "Volumen y media 20",
        category: "Volumen",
        badges: &[
            Badge::Bar(Swatch::Bull),
            Badge::Bar(Swatch::Bear),
            Badge::Line(Swatch::VolumeMa),
        ],
        summary: "Número de acciones negociadas en cada vela, coloreado según sea alcista (verde) o bajista (rojo), y su media simple de 20 velas.",
        how: "Las barras representan el volumen de cada vela. La línea «Media 20» es la SMA de los últimos 20 volúmenes.",
        reading: "Un movimiento de precio con volumen muy superior a la media (pico sobre la línea naranja) tiene más probabilidades de continuar que uno con poco volumen. Las subidas con volumen decreciente o las caídas con volumen flojo suelen indicar falta de convicción. Un pico de volumen extremo en máximos o mínimos puede marcar un punto de agotamiento.",
        caution: "El volumen de las velas intradía depende del feed (IEX solo recoge parte del mercado frente a SIP consolidado), así que los valores absolutos pueden variar según el feed seleccionado.",
    },
    // --------------------------------------------------------------- paneles ----
    Doc {
        name: "RSI (14)",
        category: "Panel de momento",
        badges: &[
            Badge::Line(Swatch::Rsi),
            Badge::Dashed(Swatch::Guide),
        ],
        summary: "Índice de Fuerza Relativa de Wilder: un oscilador entre 0 y 100 que compara la magnitud de las subidas recientes con la de las bajadas.",
        how: "Se calculan las variaciones diarias; ganancia media y pérdida media de las últimas 14 velas se suavizan con el método de Wilder: media = (media anterior × 13 + valor actual) / 14. RS = ganancia media / pérdida media; RSI = 100 − 100 / (1 + RS).",
        reading: "Por encima de 70 (guía superior) se considera sobrecompra y por debajo de 30 (guía inferior) sobreventa; 50 es la línea divisoria entre fuerza compradora y vendedora. Un RSI que sale de la zona de sobreventa o entra en sobrecompra puede anticipar un giro, y las divergencias (el precio hace nuevos máximos y el RSI, máximos más bajos) suelen avisar de pérdida de impulso.",
        caution: "En tendencias potentes el RSI puede permanecer mucho tiempo por encima de 70 o por debajo de 30 sin que el precio gire; no debe usarse como señal automática de entrada o salida.",
    },
    Doc {
        name: "MACD (12, 26, 9)",
        category: "Panel de momento y tendencia",
        badges: &[
            Badge::Line(Swatch::Macd),
            Badge::Line(Swatch::Signal),
            Badge::Bar(Swatch::Bull),
            Badge::Bar(Swatch::Bear),
        ],
        summary: "Diferencia entre una EMA rápida (12) y una lenta (26), acompañada de una línea de señal (EMA de 9 periodos del MACD) y un histograma.",
        how: "MACD = EMA(12) − EMA(26). Señal = EMA(9) del MACD. Histograma = MACD − Señal (barras verdes si es positivo, rojas si es negativo).",
        reading: "El MACD por encima de cero indica que la media corta está por encima de la larga (sesgo alcista). Un cruce del MACD por encima de la línea de señal es una señal alcista, y por debajo, bajista. El histograma mide la distancia entre ambas líneas: cuanto más crecen las barras, más se acelera el movimiento; cuando empiezan a encogerse, el impulso pierde fuerza. Las divergencias entre el MACD y el precio también avisan de agotamiento.",
        caution: "Al basarse en dos EMAs, es un indicador retrasado y genera cruces falsos en mercados laterales. Los valores del eje dependen de la escala del precio (son diferencias en dólares, no porcentajes).",
    },
    Doc {
        name: "Estocástico (14, 3, 3)",
        category: "Panel de momento",
        badges: &[
            Badge::Line(Swatch::StochK),
            Badge::Line(Swatch::StochD),
            Badge::Dashed(Swatch::Guide),
        ],
        summary: "Oscilador entre 0 y 100 que mide dónde est\u{e1} el cierre dentro del rango de máximos y mínimos de las últimas 14 velas (versión lenta).",
        how: "%K bruto = 100 × (Cierre − Mínimo de 14) / (Máximo de 14 − Mínimo de 14). Después se suaviza con una SMA de 3 para obtener el %K lento (línea naranja), y el %D (línea azul) es una SMA de 3 del %K.",
        reading: "Cerca de 100 el cierre está en la parte alta del rango (presión compradora) y cerca de 0, en la parte baja. Por encima de 80 (guía superior) se habla de sobrecompra y por debajo de 20 (guía inferior), de sobreventa. El cruce del %K por encima del %D desde la zona baja es una señal alcista, y el cruce por debajo desde la zona alta, bajista.",
        caution: "En tendencias fuertes puede quedarse pegado a 0 o a 100 durante muchas velas; úsalo junto con la tendencia y otros indicadores, no de forma aislada.",
    },
    Doc {
        name: "ATR (14)",
        category: "Panel de volatilidad",
        badges: &[Badge::Line(Swatch::Atr)],
        summary: "Average True Range: mide cuánto se mueve el precio, en valor absoluto, por término medio; no indica dirección.",
        how: "Rango verdadero = mayor de: Máximo − Mínimo, |Máximo − Cierre anterior| y |Mínimo − Cierre anterior| (incluye huecos). El ATR es la media de los primeros 14 rangos verdaderos y después se suaviza con Wilder: ATR = (ATR anterior × 13 + rango verdadero) / 14.",
        reading: "Un ATR creciente indica que la volatilidad aumenta (movimientos más amplios y mayor riesgo); uno decreciente, que el mercado se calma. Sirve para dimensionar objetivos y stops: por ejemplo, colocar un stop a 1,5 o 2 veces el ATR del precio, o ajustar el tamaño de la posición para arriesgar siempre lo mismo. En caídas bruscas el ATR suele dispararse.",
        caution: "Es un valor en dólares (o en la unidad del precio) y depende de la escala del activo: un ATR de 2 significa algo muy distinto en una acción de 20 $ que en una de 500 $. No da señales de compra o venta.",
    },
    // ------------------------------------------------------------------- extra ----
    Doc {
        name: "Escala logarítmica",
        category: "Opción de la gráfica de precios",
        badges: &[Badge::Line(Swatch::Subtle)],
        summary: "En lugar de distancias verticales proporcionales a los dólares, cada intervalo representa la misma variación porcentual.",
        how: "El eje Y se transforma con log₁₀(precio). Una subida de 10 a 20 $ (100 %) ocupa la misma altura que una de 100 a 200 $ (también 100 %), mientras que en escala lineal la segunda ocuparía diez veces más.",
        reading: "Recomendada para rangos largos (1A, 5A) o activos muy volátiles: evita que los movimientos porcentuales pequeños a precios altos queden aplastados. En intradía suele ser indistinguible de la escala lineal.",
        caution: "Solo se aplica a la gráfica de precios; los paneles (volumen, RSI, MACD, estocástico y ATR) siempre usan su propia escala lineal.",
    },
];

/// Dibuja la pestaña de ayuda completa (con desplazamiento vertical).
pub fn show(ui: &mut Ui, pal: &Palette) {
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(4.0);
            ui.label(
                RichText::new("Guía de indicadores")
                    .strong()
                    .size(22.0)
                    .color(pal.heading),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "Cada indicador se dibuja en la gráfica con un color fijo. La leyenda situada encima de cada panel muestra ese color, el nombre del indicador y su último valor. Activa o desactiva indicadores desde el menú «Indicadores» de la barra superior.",
                )
                .size(14.0)
                .color(pal.text),
            );
            ui.add_space(10.0);

            legend_help_card(ui, pal);
            ui.add_space(12.0);

            let two_cols = ui.available_width() >= 1320.0;
            let mut idx = 0usize;
            while idx < DOCS.len() {
                let category = DOCS[idx].category;
                let start = idx;
                while idx < DOCS.len() && DOCS[idx].category == category {
                    idx += 1;
                }
                let group = &DOCS[start..idx];

                ui.add_space(8.0);
                ui.label(RichText::new(category).strong().size(14.0).color(pal.muted));
                ui.add_space(4.0);

                if two_cols && group.len() >= 2 {
                    for pair in group.chunks(2) {
                        if pair.len() == 2 {
                            ui.columns(2, |cols| {
                                doc_card(&mut cols[0], &pair[0], pal);
                                doc_card(&mut cols[1], &pair[1], pal);
                            });
                        } else {
                            doc_card(ui, &pair[0], pal);
                        }
                        ui.add_space(10.0);
                    }
                } else {
                    for doc in group {
                        doc_card(ui, doc, pal);
                        ui.add_space(10.0);
                    }
                }
            }

            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "Aviso: los indicadores se calculan solo con las velas cargadas en pantalla y tienen fines informativos; no constituyen asesoramiento financiero.",
                )
                .size(12.0)
                .color(pal.muted),
            );
            ui.add_space(8.0);
        });
}

fn legend_help_card(ui: &mut Ui, pal: &Palette) {
    card_frame(pal).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.label(
            RichText::new("Cómo leer la leyenda y la gráfica")
                .strong()
                .size(16.0)
                .color(pal.heading),
        );
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            badge(ui, Badge::Line(Swatch::Sma20), pal);
            ui.label(
                RichText::new("Línea continua: indicador superpuesto o trazado del panel.")
                    .size(13.0)
                    .color(pal.text),
            );
            ui.add_space(12.0);
            badge(ui, Badge::Dashed(Swatch::Subtle), pal);
            ui.label(
                RichText::new("Línea discontinua: nivel de referencia o guía (por ejemplo 30/70 del RSI).")
                    .size(13.0)
                    .color(pal.text),
            );
        });
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            badge(ui, Badge::Bar(Swatch::Bull), pal);
            ui.label(
                RichText::new("Verde: vela alcista, volumen alcista o histograma positivo.")
                    .size(13.0)
                    .color(pal.text),
            );
            ui.add_space(12.0);
            badge(ui, Badge::Bar(Swatch::Bear), pal);
            ui.label(
                RichText::new("Rojo: vela bajista, volumen bajista o histograma negativo.")
                    .size(13.0)
                    .color(pal.text),
            );
        });
        ui.add_space(6.0);
        ui.label(
            RichText::new(
                "Pasa el ratón por cualquier gráfica para ver en el tooltip los valores exactos de la vela y de los indicadores activos en ese punto.",
            )
            .size(13.0)
            .color(pal.muted),
        );
    });
}

fn doc_card(ui: &mut Ui, doc: &Doc, pal: &Palette) {
    card_frame(pal).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            for b in doc.badges {
                badge(ui, *b, pal);
            }
            ui.label(
                RichText::new(doc.name)
                    .strong()
                    .size(16.0)
                    .color(pal.heading),
            );
        });
        ui.add_space(2.0);
        ui.label(RichText::new(doc.summary).size(14.0).color(pal.text));
        ui.add_space(6.0);
        doc_line(ui, "Cómo se calcula", doc.how, pal);
        doc_line(ui, "Cómo interpretarlo", doc.reading, pal);
        doc_line(ui, "Conviene saber", doc.caution, pal);
    });
}

fn doc_line(ui: &mut Ui, label: &str, text: &str, pal: &Palette) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(
            RichText::new(format!("{label}:"))
                .strong()
                .size(13.0)
                .color(pal.muted),
        );
        ui.label(RichText::new(text).size(13.0).color(pal.text));
    });
    ui.add_space(3.0);
}

fn card_frame(pal: &Palette) -> egui::Frame {
    egui::Frame::NONE
        .fill(pal.panel)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(16, 12))
}

/// Muestra de color equivalente a la de la leyenda de la gráfica.
fn badge(ui: &mut Ui, badge: Badge, pal: &Palette) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(22.0, 12.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let y = rect.center().y;
    match badge {
        Badge::Line(swatch) => {
            let color = swatch.color(pal);
            painter.line_segment(
                [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
                Stroke::new(2.0, color),
            );
        }
        Badge::Dashed(swatch) => {
            let color = swatch.color(pal);
            let mut x = rect.left();
            while x < rect.right() {
                let end = (x + 5.0).min(rect.right());
                painter.line_segment(
                    [egui::pos2(x, y), egui::pos2(end, y)],
                    Stroke::new(2.0, color),
                );
                x += 8.0;
            }
        }
        Badge::Bar(swatch) => {
            let color = swatch.color(pal);
            painter.rect_filled(
                egui::Rect::from_center_size(rect.center(), egui::vec2(10.0, 10.0)),
                1.0,
                color,
            );
        }
    }
}
