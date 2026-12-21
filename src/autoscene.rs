//! Escenas automáticas: «cuando esté abierto este programa, pon esta escena». Se mira una vez
//! por segundo qué programas hay abiertos y solo se cambia de escena cuando cambia lo que
//! coincide: si cambias de escena a mano, se respeta hasta el próximo cambio (abrir o cerrar
//! el juego). Si coinciden varias reglas gana el programa abierto más tarde: el juego, que
//! arranca después de su lanzador (que sigue abierto durante la partida).

use crate::config::AutoScenes;

/// Recuerda la última regla que coincidió para cambiar solo en los cambios.
#[derive(Default)]
pub struct AutoSwitcher {
    /// None = aún no se ha mirado nunca; Some(None) = no coincidía ninguna.
    last: Option<Option<(String, String)>>,
}

/// Nombre del ejecutable para comparar: minúsculas y sin «.exe».
pub fn normalize(exe: &str) -> String {
    let e = exe.trim().to_lowercase();
    e.strip_suffix(".exe").unwrap_or(&e).to_owned()
}

/// Un programa abierto: su ejecutable (normalizado) y cuándo se abrió (cualquier unidad
/// creciente; 0 si no se sabe).
pub type Running = (String, u64);

/// Cuándo se abrió el programa de la regla (el más reciente si hay varios), si está abierto.
fn started(rule_exe: &str, running: &[Running]) -> Option<u64> {
    let want = normalize(rule_exe);
    if want.is_empty() {
        return None;
    }
    running.iter().filter(|(r, _)| *r == want).map(|(_, t)| *t).max()
}

impl AutoSwitcher {
    /// `running`: los programas abiertos. Devuelve la escena a poner, si toca.
    pub fn tick(&mut self, cfg: &AutoScenes, running: &[Running]) -> Option<String> {
        if !cfg.enabled {
            self.last = None;
            return None;
        }
        // De las reglas cuyo programa está abierto, la del abierto más tarde (a igualdad, la
        // primera de la lista).
        let mut best: Option<(u64, &crate::config::AutoSceneRule)> = None;
        for r in &cfg.rules {
            if let Some(t) = started(&r.exe, running)
                && best.is_none_or(|(bt, _)| t > bt)
            {
                best = Some((t, r));
            }
        }
        let now = best.map(|(_, r)| (r.exe.clone(), r.scene.clone()));
        let first = self.last.is_none();
        let changed = self.last.as_ref() != Some(&now);
        self.last = Some(now.clone());
        if !changed {
            return None;
        }
        match now {
            Some((_, scene)) => Some(scene),
            // Al arrancar Streamingo sin ningún programa abierto no se toca la escena.
            None if first => None,
            None => cfg.fallback.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AutoSceneRule;

    fn cfg() -> AutoScenes {
        AutoScenes {
            enabled: true,
            rules: vec![AutoSceneRule { exe: "League of Legends.exe".into(), scene: "Partida".into() }, AutoSceneRule { exe: "LeagueClientUx".into(), scene: "Cliente".into() }],
            fallback: Some("Charlando".into()),
        }
    }

    /// Programas abiertos, en el orden en que se abrieron.
    fn run(list: &[&str]) -> Vec<Running> {
        list.iter().enumerate().map(|(i, s)| (normalize(s), i as u64 + 1)).collect()
    }

    #[test]
    fn sigue_al_juego_y_respeta_los_cambios_a_mano() {
        let c = cfg();
        let mut s = AutoSwitcher::default();
        // Al abrir Streamingo sin nada: no toca la escena.
        assert_eq!(s.tick(&c, &run(&["explorer.exe"])), None);
        // Se abre el cliente.
        assert_eq!(s.tick(&c, &run(&["explorer.exe", "LeagueClientUx.exe"])).as_deref(), Some("Cliente"));
        // Sigue igual: no se vuelve a poner (si cambiaste a mano, se queda).
        assert_eq!(s.tick(&c, &run(&["LeagueClientUx.exe"])), None);
        // Empieza la partida: el juego gana aunque el cliente siga abierto (se abrió después).
        assert_eq!(s.tick(&c, &run(&["LeagueClientUx.exe", "League of Legends.exe"])).as_deref(), Some("Partida"));
        // Acaba la partida: vuelta al cliente.
        assert_eq!(s.tick(&c, &run(&["LeagueClientUx.exe"])).as_deref(), Some("Cliente"));
        // Se cierra todo: a la escena de vuelta.
        assert_eq!(s.tick(&c, &run(&[])).as_deref(), Some("Charlando"));
        assert_eq!(s.tick(&c, &run(&[])), None);
    }

    #[test]
    fn al_arrancar_con_el_juego_abierto_pone_su_escena() {
        let mut s = AutoSwitcher::default();
        assert_eq!(s.tick(&cfg(), &run(&["League of Legends.exe"])).as_deref(), Some("Partida"));
    }

    #[test]
    fn apagadas_no_hacen_nada_y_al_encender_miran_de_nuevo() {
        let mut c = cfg();
        c.enabled = false;
        let mut s = AutoSwitcher::default();
        assert_eq!(s.tick(&c, &run(&["League of Legends.exe"])), None);
        c.enabled = true;
        assert_eq!(s.tick(&c, &run(&["League of Legends.exe"])).as_deref(), Some("Partida"));
    }

    #[test]
    fn gana_el_abierto_mas_tarde_aunque_su_regla_vaya_despues() {
        let mut c = cfg();
        c.rules.reverse(); // el cliente primero en la lista
        let mut s = AutoSwitcher::default();
        assert_eq!(s.tick(&c, &run(&["LeagueClientUx.exe", "League of Legends.exe"])).as_deref(), Some("Partida"));
        // Con la misma hora gana la primera de la lista.
        let same = vec![(normalize("LeagueClientUx.exe"), 5), (normalize("League of Legends.exe"), 5)];
        let mut s = AutoSwitcher::default();
        assert_eq!(s.tick(&c, &same).as_deref(), Some("Cliente"));
    }

    #[test]
    fn sin_escena_de_vuelta_se_queda_donde_esta() {
        let mut c = cfg();
        c.fallback = None;
        let mut s = AutoSwitcher::default();
        assert_eq!(s.tick(&c, &run(&["League of Legends.exe"])).as_deref(), Some("Partida"));
        assert_eq!(s.tick(&c, &run(&[])), None);
    }
}
