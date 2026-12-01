//! A story for the ledger's tests, in steps a test can read the chain between: a trader who
//! comes direct and one a partner routed, a roll with its funding, the price falling until a
//! keeper liquidates both in part, and the direct trader closing what is left. It runs on
//! either bench, as the scenario does.

use maker_run::link::Outgoing;
use maker_state::Key;
use serde_json::{json, Value};
use solana_address::Address;
use solana_instruction::{AccountMeta, Instruction};
use solana_keypair::Keypair;
use solana_signer::Signer;
use whether_perps_collateral::token::TOKEN_PROGRAM_ID;
use whether_perps_services::chain::Chain;
use whether_perps_services::client::Id;
use whether_perps_services::numbers::USDC;
use whether_perps_services::relayer::{create_token_account, token_account};
use whether_program_core::{Side, LOT_ONE};

use super::*;

/// Who the story adds to the stage, and the market it is told in.
pub struct Story {
    /// A trader whose flow a partner routed.
    pub routed: Keypair,
    pub routed_tokens: Address,
    /// Dallas at a week.
    pub week: Id,
}

impl Story {
    /// The stage open for trading, and the routed trader with lamports and test tokens.
    pub fn open(stage: &Stage, bench: &mut dyn Bench) -> Story {
        open_for_trading(stage, bench.chain());
        let routed = Keypair::new();
        bench.airdrop(&routed.pubkey(), 5 * SOL).unwrap();
        let platform = stage.platform.pubkey();
        let routed_tokens = token_account(&routed.pubkey(), &stage.mint, &TOKEN_PROGRAM_ID);
        let mut mint_to = vec![7u8];
        mint_to.extend((10_000 * USDC as u64).to_le_bytes());
        bench
            .chain()
            .send(
                &[
                    create_token_account(
                        &platform,
                        &routed.pubkey(),
                        &stage.mint,
                        &TOKEN_PROGRAM_ID,
                    ),
                    Instruction {
                        program_id: TOKEN_PROGRAM_ID,
                        accounts: vec![
                            AccountMeta::new(stage.mint, false),
                            AccountMeta::new(routed_tokens, false),
                            AccountMeta::new_readonly(platform, true),
                        ],
                        data: mint_to,
                    },
                ],
                &stage.platform,
                &[],
            )
            .unwrap()
            .ok()
            .unwrap();
        let week = registry(&stage.paths())
            .id(&Key::new("dallas_tavg", "1W"))
            .expect("listed");
        Story {
            routed,
            routed_tokens,
            week,
        }
    }

    /// A `partners.json` of the test's own: one broker, whose one account is the routed
    /// trader's.
    pub fn partners(&self) -> Value {
        json!({"partners": [{
            "id": "example-broker", "kind": "introducing_broker", "share": 0.25,
            "fee_holiday_until": null, "accounts": [self.routed.pubkey().to_string()],
        }]})
    }

    fn trade(
        &self,
        stage: &Stage,
        chain: &mut dyn Chain,
        who: &Keypair,
        tokens: &Address,
        side: Side,
        lots: i64,
    ) {
        let instruction = stage.program.trade(
            &who.pubkey(),
            tokens,
            &stage.house.pubkey(),
            self.week,
            &TOKEN_PROGRAM_ID,
            side,
            lots,
            None,
            None,
        );
        chain.send(&[instruction], who, &[]).unwrap().ok().unwrap();
    }

    /// The direct trader buys two lots and the routed one buys one.
    pub fn trades(&self, stage: &Stage, chain: &mut dyn Chain) {
        let tokens = stage.tokens_of(&stage.trader);
        self.trade(stage, chain, &stage.trader, &tokens, Side::Buy, 2 * LOT_ONE);
        self.trade(
            stage,
            chain,
            &self.routed,
            &self.routed_tokens,
            Side::Buy,
            LOT_ONE,
        );
    }

    /// The next day's price file, with Dallas eight daily moves lower: the roll's funding is
    /// added, the house publishes its update, and a keeper moves the marks and liquidates.
    /// Returns how many positions it liquidated.
    pub fn roll_and_liquidate(&self, stage: &Stage, chain: &mut dyn Chain) -> usize {
        let second = prices("2026-11-22", 16.0);
        let report = publish(stage, chain, &second);
        assert_eq!(report.published, 30, "{:?}", report.failed);
        leave(
            &stage.paths(),
            &Outgoing::Update {
                sequence: 2,
                entries: update(&second),
            },
        );
        assert_eq!(stage.link().step(chain, T0 + 4, true).unwrap().0, 1);
        let did = keep(
            chain,
            &stage.program,
            &stage.keeper,
            &stage.tokens_of(&stage.keeper),
        );
        assert!(did.failed.is_empty(), "{:?}", did.failed);
        did.liquidations
    }

    /// The direct trader sells what the liquidation left. Returns how much that was.
    pub fn close(&self, stage: &Stage, chain: &mut dyn Chain) -> i64 {
        let left = position(
            chain,
            &stage.program,
            &stage.trader.pubkey(),
            &stage.house.pubkey(),
            self.week,
        )
        .expect("some of it is left")
        .lots;
        let tokens = stage.tokens_of(&stage.trader);
        self.trade(stage, chain, &stage.trader, &tokens, Side::Sell, left);
        left
    }
}
