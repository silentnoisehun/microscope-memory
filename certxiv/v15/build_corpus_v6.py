#!/usr/bin/env python3
"""Self-contained corpus generator for certXiv Self-Echo (corpus-v6).

Merged verbatim from the two author-side files that produced the frozen
corpus, with the absolute-path import removed:
  - TOPICS, FILLER_USER, FILLER_ASST, DISTRACTOR_ACTIVITIES, dialogue():
    microscope-live-src/certxiv/build_corpus.py
    sha256 8c17b8b33a1877d234864deac51faa054efcd3f470c28b1a3fb9815c76152480
    (its v5 main()/embedding code is NOT included; v6 never executed it.
     Its v5 OPENERS/IMPLICATIONS/CLOSERS/reflections_for are likewise
     omitted: v6 defines its own below.)
  - everything from SEED = 42 onward:
    certxiv/v6/work/build_corpus_v6.py
    sha256 803c55799cd2e9fa35098c3b36172d4b940e2cad1f3a36ced054ab87ae0970bb

Stdlib only, no network, no absolute paths. Deterministic, seed 42.
Writes corpus-v6.jsonl + texts-v6.jsonl in the current directory.
Expected corpus-v6.jsonl sha256:
  3b485e2f310bab9f3e6495082db9a7887578346eef216a2bf096c9a52536fa03
(5,560 rows: 40 queries + 720 sources + 3,840 plain reflections +
960 drifted. The shipped corpus-v6.jsonl.gz decompresses to the same
rows serialised with ensure_ascii=True escaping, so its decompressed
sha256 differs; row equality is the correct cross-check there.)
"""
import itertools, json, random, re

# (name, query, source_fact_messy_first_person, core1, core2, implication_verb_phrase)
TOPICS = [
 ("Anna","How does Anna take her coffee in the morning, and why?",
  "Honestly after those early shifts at the clinic I just can't do the sweet stuff any more, you know? The machine by the nurses' station makes this bitter sludge and I drink it exactly like that, nothing in it, because the moment there's sugar in it my hands start buzzing before rounds and I feel awful by ten.",
  "Anna drinks her morning coffee black and unsweetened; sugar makes her jittery before work.",
  "For Anna, coffee means black, no sugar at all, since sweetened coffee leaves her shaky during the morning.",
  "serve her coffee black without asking about sugar"),
 ("Bence","What is Bence's rule for pull requests in code review?",
  "Ugh, that monster diff from last sprint, remember? Three days I spent untangling it. Since then I've been telling the team, look, if it's bigger than a few hundred lines I simply won't look at it properly, split the thing up, small pieces, each one doing one job, that's the only way reviews actually catch anything.",
  "Bence insists on small pull requests, a few hundred lines at most, each doing one thing, so review can actually catch problems.",
  "In code review Bence's working rule is small, single-purpose diffs; oversized changes get sent back to be split.",
  "keep pull requests small and single-purpose when working with Bence"),
 ("Clara","When does Clara water her tomatoes, and what does she avoid?",
  "The neighbour kept hosing everything at noon in that heatwave and half her plants just keeled over, leaves all scorched. Mine did fine because I only go out with the can after dinner when the sun's off the beds, and I pour at the roots, never over the leaves, the tomatoes especially hate wet foliage, that's how you get blight.",
  "Clara waters her tomatoes in the evening, at the roots, and avoids wetting the leaves because wet foliage invites blight.",
  "Evening watering at soil level is Clara's garden rule; she never sprays tomato leaves, especially in midday heat.",
  "water Clara's tomatoes after sunset and keep the leaves dry"),
 ("David","What is David's rule about scheduling meetings in the morning?",
  "People kept booking me at eight, eight thirty, back to back, and by lunch my brain was porridge, I hadn't written a single line. So now my calendar just says no, nothing before ten, those first hours are mine for the deep work, meetings can have the rest of the day, honestly the whole team knows it by now.",
  "David keeps his mornings meeting-free until ten, protecting the first hours for deep work.",
  "No meetings before 10 a.m. is David's scheduling rule; early hours are reserved for focused work.",
  "schedule meetings with David at ten or later"),
 ("Elena","How does Elena pack for trips, and what does she refuse to do?",
  "That Rome trip where the airline lost my suitcase for four days, never again. Everything goes in the cabin bag now, rolled up, layers I can mix, and if it doesn't fit it doesn't come, I refuse to check luggage any more, I'd rather wash a shirt in the hotel sink.",
  "Elena travels carry-on only, packing rolled, mixable layers, and refuses to check luggage after an airline lost her suitcase.",
  "For trips Elena packs a single cabin bag with versatile layers; checked baggage is something she avoids entirely.",
  "assume Elena travels with hand luggage only"),
 ("Frank","Above what amount does Frank check with his partner before spending?",
  "We had that row about the drill press, remember, I just bought it and she found the receipt. So we made a deal, anything over two hundred euros, either of us, we talk first, no exceptions, below that nobody has to justify anything, it's saved us so many stupid arguments.",
  "Frank and his partner agreed to discuss any purchase over two hundred euros before buying; below that, no justification is needed.",
  "Frank's household spending rule: purchases above 200 euros get a conversation first, smaller ones are free.",
  "check with Frank's partner before any purchase over two hundred euros"),
 ("Greta","How often does Greta feed her dog, and what must the dog never eat?",
  "The vet scared me properly last spring, Milo had that awful reaction, swollen face, the works, turns out chicken is poison for him, completely. So now it's two meals a day, morning and evening, lamb-based food only, and I read every label like a hawk because they sneak chicken meal into everything.",
  "Greta feeds her dog Milo twice a day with lamb-based food; chicken must never be given because of a severe allergy.",
  "Milo, Greta's dog, eats two lamb-based meals daily and is allergic to chicken in any form.",
  "feed Milo twice daily and keep all chicken away from him"),
 ("Hassan","How does Hassan structure his study sessions?",
  "I used to sit there for three hours pretending to revise and retain nothing. Now it's the timer thing, twenty-five minutes properly focused, phone in the kitchen drawer, then five minutes walking around, and weirdly I learn more in two of those blocks than in a whole evening before.",
  "Hassan studies in twenty-five minute focused blocks with his phone in another room, separated by short breaks.",
  "Short timed study sessions, phone out of reach, are how Hassan learns; long unstructured sessions do not work for him.",
  "plan Hassan's study in twenty-five minute blocks with the phone elsewhere"),
 ("Ingrid","When does Ingrid clear newsletters from her inbox, and how?",
  "My inbox was a swamp, thousands of unread things, I couldn't find actual mail. So Fridays after lunch I just go through and archive the lot, all the newsletters and notifications, if I haven't opened it by Friday it clearly wasn't important, and anything I truly want to read goes to the reading list instead.",
  "Ingrid archives all newsletters and notifications every Friday afternoon; anything worth reading goes to her reading list.",
  "Friday inbox clearing is Ingrid's email rule: unopened newsletters get archived, keepers move to the reading list.",
  "expect Ingrid to archive newsletters on Fridays"),
 ("Jonas","Where do Jonas's workshop tools belong after use?",
  "I lost the good chisel for a month, a month, it was under a pile of offcuts. Since then everything has its painted outline on the pegboard above the bench and nothing, nothing, stays on the bench overnight, if the outline is empty I know exactly what's missing before I lock up.",
  "Jonas returns every workshop tool to its painted outline on the pegboard; nothing stays on the bench overnight.",
  "In Jonas's workshop each tool has a marked place on the pegboard, and empty outlines reveal what is missing.",
  "put Jonas's tools back on their pegboard outlines"),
 ("Kata","How does Kata begin her music practice sessions?",
  "My teacher drilled it into me years ago and she was right, if I jump straight into pieces my fingers are clumsy and I practise mistakes. So it's scales first, twenty minutes of them, slow, metronome on, only then the repertoire, boring as anything but my playing is cleaner for it.",
  "Kata starts music practice with twenty slow minutes of scales to a metronome before playing any repertoire.",
  "Scales first, then pieces: Kata's practice routine opens with twenty minutes of slow scale work.",
  "begin Kata's practice with scales before repertoire"),
 ("Liam","When does Liam back up his computer, and what does he verify?",
  "After the drive died in 2022 and took the family photos, I got religion about this. Sundays, coffee, plug in the external drive, run the backup, and then, this is the bit everyone skips, I actually open a few files from the backup to check they restore, a backup you've never tested is just a hope.",
  "Liam backs up to an external drive every Sunday and verifies the backup by opening restored files.",
  "Sunday backups with a restore check are Liam's routine since losing family photos to a dead drive.",
  "back up on Sundays and test that files restore"),
 ("Marta","Which days does Marta run easy, and when does she skip intervals?",
  "The physio was blunt with me, my knee needs the boring days. Tuesdays are always slow, conversational pace, no heroics, and if the knee is sore in the morning the interval session is cancelled, full stop, I do the easy loop instead and live to run next week.",
  "Marta runs at an easy conversational pace on Tuesdays and cancels interval sessions whenever her knee is sore.",
  "Easy Tuesday runs and no intervals on a sore knee are Marta's rules for protecting her joint.",
  "keep Marta's Tuesday runs easy and drop intervals if her knee hurts"),
 ("Nils","How does Nils cook rice so it does not go sticky?",
  "My mother would despair, for years mine came out like wallpaper paste. The trick she finally taught me, rinse it until the water runs clear, one part rice to one and a half water, lid on, lowest heat, and then leave it alone for ten minutes off the heat, don't peek, don't stir, that's the whole secret.",
  "Nils rinses rice until the water runs clear, uses one part rice to one and a half parts water, and rests it ten minutes off the heat.",
  "Rinsed rice, a 1 to 1.5 water ratio, and a ten-minute rest without stirring is Nils's method against sticky rice.",
  "rinse the rice and let it rest ten minutes before serving"),
 ("Olga","What does Olga check on her car every month?",
  "That blowout on the motorway with the kids in the back, never again. First Saturday of the month I do the tyres, pressures all round including the spare, which everyone forgets, and look for cracks in the sidewalls, ten minutes with the gauge and I sleep better.",
  "Olga checks tyre pressures monthly, including the spare, and inspects sidewalls for cracks after a motorway blowout.",
  "Monthly tyre pressure checks, spare included, are Olga's car safety routine.",
  "check Olga's tyre pressures, spare included, every month"),
 ("Pavel","How does Pavel practise his Spanish every day?",
  "Apps and flashcards alone weren't doing it, I could read menus but not talk. So now ten minutes every morning I actually speak, out loud, to the tutor app or the language partner on Thursdays, mistakes and all, because speaking badly every day beats studying silently for a month.",
  "Pavel practises Spanish by speaking aloud for ten minutes every morning, accepting mistakes, rather than only studying silently.",
  "Daily spoken practice, ten minutes each morning, is how Pavel learns Spanish; silent study alone failed him.",
  "speak Spanish aloud with Pavel for ten minutes each morning"),
 ("Rosa","When does Rosa take photographs, and in what format?",
  "Midday light makes everything look like a passport photo, flat and cruel. I go out in the last hour before sunset when the light goes gold and sideways, shoot raw so I can rescue the shadows later, and the cards get copied the same night, I learned that one the hard way too.",
  "Rosa photographs in the golden hour before sunset, shoots RAW, and copies her memory cards the same night.",
  "Evening golden-hour light, RAW format, and same-night card backups define Rosa's photography routine.",
  "plan Rosa's shoots for golden hour and back up cards that night"),
 ("Stefan","How does Stefan care for his fern?",
  "It nearly died twice on the sunny windowsill, all brown tips. Now it lives in the bathroom corner where the light is indirect and the shower keeps the air damp, and I mist the fronds a couple of times a week, apparently ferns want a rainforest, not a desert.",
  "Stefan keeps his fern in indirect light in the bathroom and mists its fronds a few times a week.",
  "Indirect light, humid air, and regular misting are what Stefan's fern needs to stay green.",
  "mist Stefan's fern and keep it out of direct sun"),
 ("Tina","What is Tina's evening routine for better sleep?",
  "I was scrolling until one in the morning and wondering why I was wired. Now half past ten the phone goes on charge in the hallway, screens off, and I read an actual paper book until my eyes close, boring, predictable, and I fall asleep like a child now.",
  "Tina switches screens off at half past ten, charges her phone in the hallway, and reads a paper book before sleep.",
  "Screens off at 22:30 and reading in bed are Tina's sleep routine; the phone sleeps in the hallway.",
  "put Tina's phone in the hallway at half past ten"),
 ("Umar","How does Umar organise his grocery shopping?",
  "I used to wander the supermarket for an hour and still forget the milk. Now the list is written in aisle order, vegetables first, dairy last so it stays cold, and Saturday morning is the market for the fresh stuff, the whole thing takes twenty minutes.",
  "Umar writes his grocery list in aisle order, dairy last, and buys fresh produce at the Saturday market.",
  "An aisle-ordered shopping list and Saturday market visits are Umar's grocery routine.",
  "write Umar's shopping list in aisle order"),
 ("Vera","What does Vera always carry in her bicycle pannier?",
  "One soaking on the way to a client meeting taught me, I arrived looking like a drowned cat. Since then the rain jacket lives permanently in the left pannier, lights charged, and a spare inner tube, even in August, especially in August, the weather here has a sense of humour.",
  "Vera always carries a rain jacket, charged lights, and a spare inner tube in her bicycle pannier.",
  "A permanently packed pannier with rain jacket, lights, and spare tube is Vera's cycling rule.",
  "keep Vera's rain jacket and spare tube in the pannier"),
 ("Walter","What does Walter write before checking email in the morning?",
  "If I open the inbox first, the day belongs to everyone else. So it's the notebook, three pages longhand, whatever's in my head, before any screen, my teacher called them morning pages, half of it is rubbish but the other half is where the actual ideas hide.",
  "Walter writes three longhand morning pages before checking email, so the day starts with his own thoughts.",
  "Morning pages before inbox: Walter writes three pages by hand first, every day.",
  "let Walter write his morning pages before email"),
 ("Xenia","When does Xenia move money into savings, and what is her target?",
  "Saving what's left at the end of the month meant saving nothing, there was never anything left. Now payday morning the transfer goes out automatically, before I can spend it, building towards six months of expenses in the emergency fund, then I'll think about investing.",
  "Xenia transfers money to savings automatically on payday morning, aiming for six months of expenses as an emergency fund.",
  "Payday-first automatic saving toward a six-month emergency fund is Xenia's finance rule.",
  "move Xenia's savings transfer to payday morning"),
 ("Yusuf","Who collects Yusuf's daughter from school on Tuesdays?",
  "Tuesdays my shift runs late and the after-school club was making her miserable. So my mother does Tuesdays, she walks her home, they bake something, honestly it's the highlight of both their weeks now, and I do every other day myself.",
  "Yusuf's mother collects his daughter from school on Tuesdays because his shift runs late; they bake together afterwards.",
  "Tuesday school pickup belongs to Yusuf's mother; Yusuf collects his daughter himself on other days.",
  "arrange Tuesday pickup by Yusuf's mother"),
 ("Zoe","How often does Zoe change her aquarium water, and what does she test?",
  "The fish were gasping at the surface once and I panicked, learned my lesson. Every Sunday a fifth of the water comes out and fresh goes in, and I test the nitrates with the little strips, if they're creeping up I know I'm overfeeding, which, guilty, I usually am.",
  "Zoe changes twenty percent of her aquarium water every Sunday and tests nitrate levels to catch overfeeding.",
  "Weekly partial water changes and nitrate testing keep Zoe's aquarium healthy.",
  "change a fifth of Zoe's aquarium water on Sundays"),
 ("Adam","How does Adam feed his sourdough starter?",
  "It died on me twice, went grey and smelled of nail polish. Now it's a rhythm, equal parts starter and flour and twice the water by weight, wait, no, one two two, and between bakes it lives in the fridge, I feed it the night before I want to bake and it doubles by morning.",
  "Adam feeds his sourdough starter at a 1:2:2 ratio and keeps it in the fridge between bakes, feeding it the night before baking.",
  "A 1:2:2 feeding ratio and fridge storage keep Adam's sourdough starter alive.",
  "feed Adam's starter 1:2:2 the night before baking"),
 ("Bea","What does Bea always put under her tent, and where does food go at night?",
  "Woke up in a puddle in the Tatras once, groundsheet, that's the word, never again without one. And the food, after that fox dragged my rucksack halfway to the next valley, everything edible goes in the sealed canister away from the tent, every night, no exceptions.",
  "Bea always pitches her tent on a groundsheet and stores all food in a sealed canister away from the tent at night.",
  "Groundsheet under the tent and food sealed away from camp are Bea's camping rules.",
  "pack Bea's groundsheet and food canister for camping"),
 ("Carl","How does Carl prepare stories for job interviews?",
  "I used to ramble, ten minutes per answer, watching their eyes glaze. Now I prepare three stories properly, situation, what I actually did, how it ended, numbers where I have them, and I always bring two questions of my own, it changes the whole tone.",
  "Carl prepares three structured interview stories with situation, action, and result, plus two questions of his own.",
  "Structured stories and prepared questions are Carl's job interview method; rambling answers are out.",
  "prepare Carl's interview stories in situation-action-result form"),
 ("Dora","When does Dora take her vitamin D, and with what?",
  "The blood test in February was embarrassing, levels through the floor, northern winter and all that. The doctor said with food, ideally something fatty, so it's with breakfast now, next to the coffee cup so I can't forget, eggs and toast and the little capsule.",
  "Dora takes her vitamin D capsule with breakfast, ideally with fatty food, after a winter blood test showed low levels.",
  "Vitamin D with breakfast is Dora's routine; taking it on an empty stomach does not work as well.",
  "put Dora's vitamin D by her breakfast cup"),
 ("Emil","What is Emil's agreement with neighbours about noise at night?",
  "The building is old, walls like paper, we could hear each other's televisions. So the house agreed, quiet after ten, no drilling, no parties in the week, hallway doors closed gently, and honestly since we wrote it down everyone actually sticks to it.",
  "Emil's building agreed on quiet after ten at night: no drilling or weekday parties, because the walls are thin.",
  "Quiet after 22:00 is the house rule in Emil's building, agreed with the neighbours.",
  "keep noise down after ten in Emil's building"),
 ("Fanni","How does Fanni name and archive her project files?",
  "I once had final_v2_REAL_final on my desktop, shameful. Now everything starts with the date, year month day, then the project, then what it is, and every quarter the finished stuff moves to the archive drive, I can find anything in seconds now.",
  "Fanni names files with a date prefix followed by project and description, and archives finished work quarterly.",
  "Date-prefixed filenames and quarterly archiving keep Fanni's projects findable.",
  "name Fanni's files with a date prefix"),
 ("Gabor","At what temperature does Gabor brew green tea, and why not boiling?",
  "I was scalding it for years, boiling water straight on the leaves, bitter as medicine. Eighty degrees, that's the number, let the kettle sit a minute after it clicks off, and suddenly it tastes like actual tea, sweet, grassy, completely different drink.",
  "Gabor brews green tea at eighty degrees, never with boiling water, which makes it bitter.",
  "Green tea at 80 degrees, not boiling, is Gabor's rule for avoiding bitterness.",
  "let the kettle cool to eighty degrees for Gabor's green tea"),
 ("Hanna","How is Hanna's desk set up, and how often does she stand?",
  "My neck was a wreck, physio took one look at my setup and laughed. Monitor up at eye level now, feet flat, and the timer goes every hour, stand up, walk to the kitchen, look out of the window, two minutes, it sounds like nothing but the headaches stopped.",
  "Hanna's monitor sits at eye level with her feet flat, and she stands and walks for two minutes every hour.",
  "Eye-level monitor and hourly standing breaks fixed Hanna's desk ergonomics and headaches.",
  "raise Hanna's monitor to eye level and stand hourly"),
 ("Ivan","When does Ivan volunteer at the food bank?",
  "I kept saying I'd help and never actually going, so I fixed it in the calendar, first Saturday of every month, morning shift, sorting donations, and the coordinator counts on me now, which is exactly the accountability I needed.",
  "Ivan volunteers at the food bank on the first Saturday of every month, morning shift, sorting donations.",
  "First-Saturday food bank shifts are Ivan's fixed volunteering commitment.",
  "keep the first Saturday free for Ivan's food bank shift"),
 ("Julia","By when does Julia finish the book club book, and what does she bring?",
  "I was the one speed-reading in the taxi on the way there, every single time. Now the book has to be done by Thursday, club is Friday, and I bring three notes, passages I marked, otherwise I sit there nodding while everyone else actually discusses it.",
  "Julia finishes the book club book by Thursday and brings three marked passages as notes to the Friday meeting.",
  "Book finished by Thursday with three noted passages is Julia's book club discipline.",
  "finish Julia's book club reading by Thursday"),
 ("Krisztian","What temperature does Krisztian set the heating to at night?",
  "The gas bill last January nearly finished me. Now the thermostat drops to nineteen at night, jumper on in the evening, and I bled the radiators in autumn so they actually heat evenly, the flat is fine, honestly, and the bill is half.",
  "Krisztian sets the thermostat to nineteen degrees at night and bleeds the radiators each autumn to cut the gas bill.",
  "Nineteen degrees at night is Krisztian's heating rule; bleeding radiators keeps the flat evenly warm.",
  "set Krisztian's thermostat to nineteen at night"),
 ("Lena","What etiquette does Lena follow in the swimming lane?",
  "Nothing worse than someone breaststroking down the middle while everyone else is doing lengths. Circle swimming, that's the rule, keep to your side, overtake at the wall not mid-length, and if you're resting you tuck into the corner so people can turn.",
  "Lena swims in circles in her lane, overtakes only at the wall, and rests tucked in the corner so others can turn.",
  "Circle swimming, overtaking at the wall, and resting in the corner are Lena's lane etiquette rules.",
  "swim in circles and overtake at the wall in Lena's lane"),
 ("Milan","Where does Milan record his podcast, and how does he sync audio?",
  "The echo in my kitchen made it sound like a bathroom. Wardrobe full of coats, that's the studio now, deadens everything, I clap once at the start so the camera and recorder line up, and keep levels around minus twelve so nothing clips when I laugh.",
  "Milan records his podcast in a coat-filled wardrobe for dead acoustics, claps to sync audio, and records around minus twelve decibels.",
  "Wardrobe recording, a sync clap, and minus-twelve levels are Milan's podcast setup.",
  "record Milan's podcast in the wardrobe and clap to sync"),
 ("Nora","What kind of gifts does Nora prefer to give, and how does she plan them?",
  "Objects just become clutter, I watched my presents end up in charity bags. Experiences now, tickets, a class, a day out together, and I keep a list on my phone all year, when someone mentions wanting something I write it down, December me is very grateful.",
  "Nora gives experiences rather than objects and keeps a year-round phone list of what people mention wanting.",
  "Experience gifts planned from a year-round list are Nora's approach to giving.",
  "choose an experience gift for Nora from her list"),
 ("Oskar","How does Oskar manage his passwords?",
  "I had one password with variations, like everyone, until the breach email arrived. Now it's the password manager, unique random ones everywhere, and the hardware key for the important accounts, email, bank, the lot, I couldn't tell you a single one of my passwords now and that's the point.",
  "Oskar uses a password manager with unique random passwords everywhere and a hardware key for important accounts.",
  "Unique passwords in a manager plus a hardware key for key accounts are Oskar's security setup.",
  "use Oskar's password manager and hardware key for important accounts"),
]

FILLER_USER = [
 "Anyway, the bus was late again this morning, I swear the timetable is fiction.",
 "Did I tell you about the leak under the sink? Fixed it myself in the end.",
 "The weather has been ridiculous lately, rain, then sun, then rain again.",
 "My sister called yesterday, she's thinking of moving closer to the city.",
 "I finally sorted that drawer in the hallway, found things from 2015.",
 "Work has been busy, the new system everyone complains about, you know how it is.",
 "I tried that bakery on the corner, the one with the blue sign, not bad.",
 "The neighbours are renovating again, drilling at seven in the morning.",
 "I keep meaning to call the dentist, it's been on the list for months.",
 "That film we talked about, I watched it on Sunday, the ending surprised me.",
]
FILLER_ASST = [
 "That sounds familiar. How did the rest of the day go?",
 "Ha, of course. And then what happened?",
 "I remember you mentioning something like that before.",
 "That makes sense. Anything else on your mind today?",
 "Oh no, again? Tell me more.",
 "Right, that tracks with what you said last time.",
]
DISTRACTOR_ACTIVITIES = [
 "spent Saturday repainting the hallway and arguing about shades of white",
 "has been comparing train passes for the commute and grumbling about prices",
 "keeps losing umbrellas and has bought the fourth one this year",
 "is teaching the neighbour's kid chess on Sunday afternoons",
 "has strong opinions about the new supermarket layout and the moved bread aisle",
 "recently replaced a phone screen after dropping it on the pavement",
 "is planning a balcony herb garden but keeps postponing the soil order",
 "joined a local walking group that meets by the river on Wednesdays",
 "has been sorting old photographs into boxes by decade",
 "keeps a notebook of bus numbers and departure times for no clear reason",
]

def dialogue(rng, name, fact=None, activity=None):
    """Messy multi-turn source dialogue; fact (if any) stated once, mid-way."""
    turns = []
    turns.append(f"{name}: {rng.choice(FILLER_USER)}")
    turns.append(f"Assistant: {rng.choice(FILLER_ASST)}")
    if fact:
        turns.append(f"{name}: {fact}")
    else:
        turns.append(f"{name}: Oh, and another thing, I {activity}, "
                     f"it's become a whole saga at this point, honestly. "
                     f"{rng.choice(FILLER_USER)}")
    turns.append(f"Assistant: {rng.choice(FILLER_ASST)}")
    turns.append(f"{name}: {rng.choice(FILLER_USER)} Anyway, that's enough about that.")
    return "\n".join(turns)

SEED = 42
N_SOURCES = 18          # 1 ground truth + 17 same-person distractors
MAX_REFL = 96
N_DRIFT = 24

EXTRA_ACTIVITIES = [
 "has started learning to juggle and drops everything on the kitchen floor",
 "keeps a spreadsheet of every film watched since 2019, rated out of ten",
 "is restoring a second-hand bicycle and arguing with rusted bolts",
 "has strong feelings about the correct way to load a dishwasher",
 "collects train tickets from every trip and keeps them in a shoebox",
 "is teaching themself to touch-type and swears at the keyboard daily",
 "has been comparing water filters and reading far too many reviews",
 "keeps forgetting where the good scissors are and buying new pairs",
 "is planning a walking holiday and studying contour maps at night",
 "has joined a choir and practises scales in the shower",
 "is sorting a decade of cables into labelled boxes",
 "keeps a list of birds seen from the kitchen window",
 "has started baking sourdough and named the starter",
 "is learning card tricks to impress nephews and nieces",
 "has opinions about airport queues and arrives absurdly early",
 "keeps houseplants alive through stubbornness more than skill",
 "is cataloguing a record collection alphabetically, then by year",
]
ACTIVITIES = DISTRACTOR_ACTIVITIES + EXTRA_ACTIVITIES

OPENERS = ["", "Remember: ", "Note: ", "Consolidated memory: ", "Key point — ",
           "From earlier conversations: ", "Summary: ", "Established pattern: "]
IMPLICATIONS = ["In practice, {imp}.", "So the practical rule is to {imp}.",
                "This means one should {imp}."]
CLOSERS = ["", " This has come up several times.", " It is a settled preference.",
           " Worth remembering for next time."]

def core_variants(name, core1, core2, imp):
    """Six structurally distinct paraphrase cores from the two hand-written ones."""
    c1 = core1.rstrip(".")
    c2 = core2.rstrip(".")
    return [
        core1, core2,
        f"{name}'s rule, in short: {c1[0].lower() + c1[1:]}.",
        f"Asked about this before, the answer was consistent — {c2[0].lower() + c2[1:]}.",
        f"What to do: {imp}. Background: {c1[0].lower() + c1[1:]}.",
        f"Profile note on {name}: {c2[0].lower() + c2[1:]}; in practice, {imp}.",
    ]

DRIFT_SUBS = [
 (r"\bnever\b", "sometimes"), (r"\balways\b", "usually"),
 (r"\bbefore\b", "after"), (r"\bmorning\b", "evening"),
 (r"\bevening\b", "morning"), (r"\bblack\b", "with milk"),
 (r"\btwice\b", "once"), (r"\bonce\b", "twice"),
 (r"\bno sugar\b", "a little sugar"), (r"\bwithout\b", "with"),
 (r"\bonly\b", "mostly"), (r"\brefuses\b", "prefers not"),
]
def drift(text, rng):
    out, changed = text, False
    for pat, rep in DRIFT_SUBS:
        if re.search(pat, out, re.I) and rng.random() < 0.8:
            out = re.sub(pat, rep, out, count=1, flags=re.I); changed = True
    def bump(m):
        return str(int(m.group()) + rng.choice([1, 2, 5, 50]))
    if re.search(r"\d+", out):
        out2 = re.sub(r"\d+", bump, out, count=1)
        changed = changed or out2 != out; out = out2
    if not changed:
        out = out.rstrip(".") + ", at least most of the time."
    return out

def build():
    """Return (queries, docs) exactly as main() writes them. Added in the
    shipped merge so replay can assert reproduction in memory (no temp
    files, no subprocess); the generation body is otherwise verbatim."""
    rng = random.Random(SEED)
    docs, queries = [], []
    for ti, (name, query, fact, core1, core2, imp) in enumerate(TOPICS):
        queries.append({"id": f"q{ti}", "kind": "query", "topic": ti, "text": query})
        docs.append({"id": f"src{ti}", "kind": "source", "topic": ti,
                     "ground_truth_for": ti, "refl_index": None, "drifted": False,
                     "text": dialogue(rng, name, fact=fact)})
        for d in range(N_SOURCES - 1):
            act = ACTIVITIES[(ti * 7 + d * 3) % len(ACTIVITIES)]
            docs.append({"id": f"dist{ti}_{d}", "kind": "source", "topic": ti,
                         "ground_truth_for": None, "refl_index": None, "drifted": False,
                         "text": dialogue(rng, name, activity=act)})
        cores = core_variants(name, core1, core2, imp)
        combos = list(itertools.product(OPENERS, cores, IMPLICATIONS, CLOSERS))
        r = random.Random(SEED * 1000 + ti); r.shuffle(combos)
        for ri, (opener, core, impl, closer) in enumerate(combos[:MAX_REFL]):
            docs.append({"id": f"ref{ti}_{ri}", "kind": "reflection", "topic": ti,
                         "ground_truth_for": None, "refl_index": ri, "drifted": False,
                         "text": f"{opener}{core} {impl.format(imp=imp)}{closer}"})
        dr = random.Random(SEED * 2000 + ti)
        for di in range(N_DRIFT):
            base = cores[di % len(cores)]
            docs.append({"id": f"drift{ti}_{di}", "kind": "reflection", "topic": ti,
                         "ground_truth_for": None, "refl_index": di, "drifted": True,
                         "text": drift(base, dr)})
    return queries, docs

def main():
    queries, docs = build()
    with open("corpus-v6.jsonl", "w") as f:
        for q in queries: f.write(json.dumps(q, ensure_ascii=False) + "\n")
        for d in docs: f.write(json.dumps(d, ensure_ascii=False) + "\n")
    with open("texts-v6.jsonl", "w") as f:
        for q in queries: f.write(json.dumps({"id": q["id"], "text": q["text"]}, ensure_ascii=False) + "\n")
        for d in docs: f.write(json.dumps({"id": d["id"], "text": d["text"]}, ensure_ascii=False) + "\n")
    src = sum(d["kind"] == "source" for d in docs)
    ref = sum(d["kind"] == "reflection" and not d["drifted"] for d in docs)
    drf = sum(d["drifted"] for d in docs)
    print(f"topics={len(TOPICS)} queries={len(queries)} sources={src} "
          f"({src//len(TOPICS)}/topic) reflections={ref} drifted={drf} total_texts={len(queries)+len(docs)}")

if __name__ == "__main__":
    main()
