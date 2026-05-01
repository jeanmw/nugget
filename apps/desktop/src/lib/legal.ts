// Bump these when the TOS or Privacy Policy text changes. On next
// launch the acceptance gate re-appears and the user must re-accept.
export const CURRENT_TOS_VERSION = "2026-04-30-v1";
export const CURRENT_PP_VERSION = "2026-04-30-v1";

export const TOS_TEXT = `NUGGET
TERMS OF SERVICE
Last Updated: 4/30/2026

IMPORTANT: PLEASE READ THESE TERMS CAREFULLY BEFORE USING THE SERVICE. BY DOWNLOADING, INSTALLING, OR USING NUGGET, YOU AGREE TO BE BOUND BY THESE TERMS. IF YOU DO NOT AGREE, DO NOT USE THE SERVICE. THESE TERMS INCLUDE A BINDING ARBITRATION CLAUSE AND CLASS ACTION WAIVER IN SECTION 14, WHICH AFFECT YOUR LEGAL RIGHTS.

1. Definitions

In these Terms of Service ("Terms"), the following definitions apply:

• "We," "us," or "our" refers to the operators of the Service, currently the individuals developing and maintaining the Nugget application, and any successor entity, including any company or limited liability company formed to operate the Service. Upon formation of such entity, all rights and obligations under these Terms shall be deemed assigned to and assumed by that entity.

• "Service" or "Nugget" refers to the Nugget desktop application, including all associated server infrastructure, features, functionality, updates, and documentation.

• "User," "you," or "your" refers to any individual who downloads, installs, or uses the Service.

• "Content" means all data generated through or provided in connection with your use of the Service, including but not limited to audio data, transcripts, AI-generated outputs (such as coaching nudges, audits, summaries, email drafts, and guidance cards), session planning data, attached files, and session metadata.

• "Third-Party Services" means external services that the Service integrates with or relies upon for functionality, including but not limited to transcription providers and AI model providers.

• "Recording Laws" means all applicable federal, state, local, and international laws governing the recording, interception, monitoring, or surveillance of conversations.

2. Acceptance of Terms

By downloading, installing, or otherwise using the Service, you acknowledge that you have read, understood, and agree to be bound by these Terms and our Privacy Policy (incorporated herein by reference). If you are using the Service on behalf of an organization, you represent and warrant that you have the authority to bind that organization to these Terms.

We reserve the right to modify these Terms at any time. We will use commercially reasonable efforts to notify you of material changes through the Service or other available means. Your continued use of the Service after any such modification constitutes acceptance of the modified Terms. If you do not agree to the modified Terms, you must discontinue use of the Service.

3. Description of Service

Nugget is an AI-powered coaching and analysis tool designed to assist users during and after customer Nugget calls. The Service may include features such as audio capture and transcription, AI-generated coaching prompts and analysis, post-call summaries and audits, session planning tools, and other functionality as developed from time to time.

3.1 AI Output Disclaimer. The Service uses artificial intelligence to generate content including coaching nudges, audits, summaries, and other outputs. AI-generated content may contain errors, inaccuracies, or omissions. All AI outputs are suggestions only and do not constitute professional, legal, financial, medical, or other advice of any kind. You are solely responsible for evaluating the accuracy, completeness, and suitability of any AI-generated content before relying on it or sharing it with others.

3.2 Accounts. The Service does not currently require user accounts or registration. If we introduce user accounts, registration, or authentication features in the future, you may be required to provide additional information (such as name and email address), and additional terms may apply to account-based features.

4. Recording Compliance and User Responsibilities

THIS IS A CRITICAL SECTION. PLEASE READ IT CAREFULLY.

4.1 Your Legal Obligation. The Service captures audio from your device, which may include audio from both sides of a conversation. Many jurisdictions require the consent of one or all parties to a conversation before it may be recorded. YOU ARE SOLELY AND EXCLUSIVELY RESPONSIBLE for determining and complying with all applicable Recording Laws in your jurisdiction and the jurisdiction of every other party to any recorded conversation. This includes, without limitation:

• Determining whether applicable law requires one-party or all-party consent to recording
• Obtaining all required consents from all parties before initiating any recording
• Complying with any notification, disclosure, or documentation requirements under applicable law
• Understanding that cross-jurisdictional communications may be subject to the most restrictive applicable Recording Law

4.2 No Legal Advice. We do not provide legal advice regarding Recording Laws or any other legal matter. Nothing in these Terms or in the Service constitutes legal counsel. We strongly recommend that you consult with a qualified attorney in your jurisdiction before using the Service to record any conversation.

4.3 Prohibited Uses. You shall not use the Service to record any conversation where recording is prohibited by law, regulation, court order, or contractual obligation. You shall not use the Service for any unlawful purpose, including but not limited to harassment, intimidation, or any form of illegal surveillance.

4.4 Recording Warranty. By using the Service to record any conversation, you represent and warrant that you have obtained all consents and authorizations required under all applicable Recording Laws and that your use of the recording complies with all applicable laws, regulations, and contractual obligations.

5. Data Flow and Third-Party Services

5.1 How Your Data Moves. The Service uses a combination of local processing, our server infrastructure, and Third-Party Services. Understanding how your data moves is important:

• Audio Data: Audio captured from your device is streamed directly from your device to the transcription provider. Audio does not transit through our servers. Audio is not persistently stored as audio files by the Service.

• AI Processing: Requests to AI model providers — which contain transcript excerpts and session context — are relayed through our server infrastructure to the AI provider. Our server routes these requests but is not designed to log, store, or retain the content of these requests.

• Session Data: Transcripts, audits, nudges, and other session data are stored locally on your device.

• Usage Metrics: If you have not opted out, anonymous usage metrics (which do not include transcript content, nudge text, or audit content) are sent to our server. See Section 6 for details.

5.2 Third-Party Service Access. We currently manage credentials for Third-Party Services on your behalf. Your session data is transmitted through our server infrastructure to the applicable provider for processing. The specific access model may change over time — for example, we may offer or require you to provide your own credentials for certain services in the future. Any material changes to how credentials are handled will be reflected in updated Terms.

5.3 Third-Party Service Terms. Your use of Third-Party Services is subject to those providers' own terms of service, privacy policies, and usage policies. We are not responsible for the acts or omissions of Third-Party Service providers, including but not limited to their data handling practices, service availability, pricing changes, or terms modifications. We do not control and make no representations or warranties regarding Third-Party Services.

6. Data Handling and Privacy

6.1 Data Storage. Session data — including transcripts, audits, nudges, guidance cards, and session metadata — is currently stored on your device. Our server infrastructure relays AI requests and collects anonymous usage metrics as described in this Section. Our data architecture may evolve over time.

6.2 Security. We implement commercially reasonable security measures appropriate to the nature of the data being handled. The Service uses encryption for data in transit and employs operating system security features for credential storage. The coaching overlay is excluded from screen capture via operating-system-level APIs to prevent your coaching data from being visible in screen shares.

6.3 Usage Metrics and Telemetry. The Service collects anonymous usage metrics to help us understand how the Service is used and to improve it. Metrics are enabled by default. On first use, you will be presented with a disclosure about what is collected. You may opt out of metrics collection by contacting us at howdy@nugget.rocks or through any opt-out mechanism provided in the Service. Usage metrics do not include transcript content, nudge text, audit content, or any substantive session data. Metrics are associated with a persistent anonymous installation identifier.

6.4 De-Identified Data. We may create de-identified, anonymized data derived from your use of the Service ("De-Identified Data"). De-Identified Data cannot reasonably be used to identify you or any individual participant in your recordings. We may use, disclose, license, sell, or otherwise commercialize De-Identified Data for any lawful purpose without restriction, including but not limited to: improving the Service, developing new products and services, training machine learning models, conducting and publishing research, and providing data products to third parties. This right is perpetual and survives termination of these Terms. You may opt out of the creation of De-Identified Data derived from your Content by contacting us at howdy@nugget.rocks, subject to any technical limitations.

6.5 Privacy Policy. Our collection, use, and disclosure of information is further described in our Privacy Policy, which is incorporated into these Terms by reference.

7. Acceptable Use

You agree not to:

• Use the Service in violation of any applicable law, regulation, or these Terms
• Use the Service to record conversations without required legal consent
• Reverse engineer, decompile, disassemble, or attempt to derive the source code of the Service, except to the extent expressly permitted by applicable law that cannot be waived by contract
• Modify, adapt, translate, or create derivative works based on the Service
• Sell, resell, license, sublicense, distribute, rent, lease, or lend the Service or any access thereto
• Use the Service to transmit any malicious code, virus, or harmful content
• Interfere with or disrupt the integrity or performance of the Service or our server infrastructure
• Attempt to gain unauthorized access to any systems or networks connected to the Service
• Use the Service to store, process, or transmit content that infringes any third-party rights
• Use the Service for any purpose that is competitive with or detrimental to us

8. Intellectual Property

8.1 Our IP. The Service, including all software, documentation, designs, algorithms, prompts, methodologies, and related intellectual property, is and remains our exclusive property and/or the property of our licensors. These Terms grant you a limited, non-exclusive, non-transferable, revocable license to use the Service for your internal business purposes during the term of your access.

8.2 Your Content. You retain all rights in and to your Content. By using the Service, you grant us a non-exclusive, royalty-free, worldwide license to access, process, transmit, and use your Content as necessary to (a) provide and operate the Service (including relaying data through our server infrastructure to Third-Party Services), (b) improve and develop the Service and our other products and services, (c) create De-Identified Data as described in Section 6.4, and (d) comply with applicable law.

8.3 Feedback. If you provide us with feedback, suggestions, or ideas regarding the Service ("Feedback"), you grant us a worldwide, perpetual, irrevocable, royalty-free, sublicensable license to use, modify, and incorporate such Feedback into our products and services without obligation to you.

9. Fees and Payment

9.1 Current Access. The Service is currently provided without charge. We may introduce paid plans, subscription fees, or usage-based pricing in the future. Use of any paid features or plans requires your affirmative acceptance of the applicable fees and payment terms at the time of purchase.

9.2 Third-Party Costs. If you provide your own credentials for any Third-Party Service, you are solely responsible for all charges incurred through your accounts with those providers. We have no visibility into, control over, or liability for charges billed to you by Third-Party Service providers.

9.3 No Warranty of Free Access. Current provision of the Service without charge does not create any obligation to continue providing the Service without charge, or to continue providing the Service at all.

10. Disclaimer of Warranties

THE SERVICE IS PROVIDED "AS IS" AND "AS AVAILABLE" WITHOUT WARRANTIES OF ANY KIND, WHETHER EXPRESS, IMPLIED, STATUTORY, OR OTHERWISE. TO THE MAXIMUM EXTENT PERMITTED BY APPLICABLE LAW, WE DISCLAIM ALL WARRANTIES, INCLUDING BUT NOT LIMITED TO IMPLIED WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE, TITLE, NON-INFRINGEMENT, AND ANY WARRANTIES ARISING FROM COURSE OF DEALING, USAGE, OR TRADE PRACTICE.

Without limiting the foregoing, we make no warranty that:

• The Service will meet your requirements or expectations
• The Service will be uninterrupted, timely, secure, or error-free
• Any AI-generated content will be accurate, complete, reliable, or suitable for any purpose
• The Service will be compatible with any particular hardware, software, or network configuration
• Any defects in the Service will be corrected
• The Service will successfully capture, transcribe, or process audio in all environments or conditions

AI Limitations. You expressly acknowledge that AI systems are probabilistic and may produce outputs that are inaccurate, misleading, incomplete, or inappropriate. The Service's features are tools to assist your judgment, not replacements for it.

11. Limitation of Liability

11.1 EXCLUSION OF CONSEQUENTIAL DAMAGES. TO THE MAXIMUM EXTENT PERMITTED BY APPLICABLE LAW, IN NO EVENT SHALL WE, OUR OPERATORS, DEVELOPERS, OFFICERS, DIRECTORS, EMPLOYEES, AGENTS, SUPPLIERS, LICENSORS, SUCCESSORS, OR ASSIGNS BE LIABLE FOR ANY INDIRECT, INCIDENTAL, SPECIAL, CONSEQUENTIAL, EXEMPLARY, OR PUNITIVE DAMAGES, OR ANY LOSS OF PROFITS, REVENUE, DATA, GOODWILL, BUSINESS OPPORTUNITY, OR ANTICIPATED SAVINGS, WHETHER ARISING FROM CONTRACT, TORT (INCLUDING NEGLIGENCE), STRICT LIABILITY, OR ANY OTHER LEGAL THEORY, EVEN IF WE HAVE BEEN ADVISED OF THE POSSIBILITY OF SUCH DAMAGES.

11.2 CAP ON LIABILITY. TO THE MAXIMUM EXTENT PERMITTED BY APPLICABLE LAW, OUR TOTAL AGGREGATE LIABILITY TO YOU FOR ALL CLAIMS ARISING OUT OF OR RELATING TO THESE TERMS OR THE SERVICE SHALL NOT EXCEED THE GREATER OF: (A) THE TOTAL FEES ACTUALLY PAID BY YOU TO US IN THE SIX (6) MONTHS IMMEDIATELY PRECEDING THE EVENT GIVING RISE TO THE CLAIM; OR (B) ONE HUNDRED DOLLARS ($100.00). THIS IS A CAP ON TOTAL AGGREGATE LIABILITY ACROSS ALL CLAIMS AND ALL CLAIMANTS, NOT A PER-CLAIM OR PER-PERSON AMOUNT.

11.3 BASIS OF THE BARGAIN. THE LIMITATIONS IN THIS SECTION ARE A FUNDAMENTAL ELEMENT OF THE BASIS OF THE BARGAIN BETWEEN YOU AND US. THE SERVICE WOULD NOT BE PROVIDED WITHOUT SUCH LIMITATIONS.

11.4 Specific Exclusions. Without limiting the generality of the foregoing, we shall have no liability whatsoever for: (a) any consequences arising from your failure to comply with Recording Laws; (b) the accuracy, completeness, or suitability of any AI-generated content; (c) any loss or corruption of data; (d) any actions, omissions, or practices of Third-Party Service providers; or (e) any use of the Service provided without charge.

12. Indemnification

12.1 Your Indemnification Obligations. You agree to indemnify, defend, and hold harmless us and our operators, developers, officers, directors, employees, agents, successors, and assigns from and against any and all claims, damages, losses, liabilities, costs, and expenses (including reasonable attorneys' fees) arising out of or relating to:

• Your use of the Service, including any recording made using the Service
• Your failure to obtain required consents under applicable Recording Laws
• Your violation of any applicable law, regulation, or third-party right
• Your Content or your use of your Content
• Your breach of any representation, warranty, or obligation under these Terms
• Any claim by a third party arising from or related to your use of the Service

12.2 Procedure. We will make commercially reasonable efforts to notify you of any claim subject to indemnification; provided, however, that failure to provide such notice shall not relieve you of your indemnification obligations except to the extent you are materially prejudiced by such failure. You shall have sole control of the defense and settlement of any such claim, provided that you shall not settle any claim that imposes any obligation on us or admits any liability on our behalf without our prior written consent.

13. Term and Termination

13.1 Term. These Terms are effective as of the date you first use the Service and continue until terminated.

13.2 Termination by You. You may terminate your use of the Service at any time by uninstalling the application and ceasing all use.

13.3 Termination by Us. We may suspend, modify, limit, or terminate the Service or your ability to access it, in whole or in part, at any time, with or without cause, with or without notice, and without liability to you. This includes, without limitation, the right to discontinue the Service entirely or to cease relaying requests through our server infrastructure.

13.4 Survival. Upon termination: (a) your license to use the Service immediately ceases; (b) you shall uninstall and cease all use of the Service; (c) we have no obligation to maintain, provide access to, or return any data. Sections 4, 6.4, 8, 10, 11, 12, 14, and 15 survive termination.

14. Dispute Resolution and Arbitration

PLEASE READ THIS SECTION CAREFULLY. IT AFFECTS YOUR LEGAL RIGHTS, INCLUDING YOUR RIGHT TO FILE A LAWSUIT IN COURT.

14.1 Informal Resolution. Before initiating any formal dispute resolution proceeding, you agree to first contact us at howdy@nugget.rocks and attempt to resolve the dispute informally for at least thirty (30) days.

14.2 Binding Arbitration. If informal resolution is unsuccessful, any dispute, claim, or controversy arising out of or relating to these Terms or the Service shall be resolved by binding arbitration administered by JAMS in accordance with its Streamlined Arbitration Rules and Procedures. The arbitration shall be conducted by a single arbitrator in San Francisco, California (or, at the election of the claimant, by videoconference). The arbitrator's decision shall be final, binding, and enforceable in any court of competent jurisdiction.

14.3 Class Action Waiver. YOU AND WE EACH WAIVE THE RIGHT TO A TRIAL BY JURY AND THE RIGHT TO PARTICIPATE IN A CLASS ACTION, COLLECTIVE ACTION, OR REPRESENTATIVE PROCEEDING. ALL CLAIMS AND DISPUTES MUST BE BROUGHT IN THE PARTIES' INDIVIDUAL CAPACITY AND NOT AS A PLAINTIFF OR CLASS MEMBER IN ANY PURPORTED CLASS, COLLECTIVE, OR REPRESENTATIVE PROCEEDING.

14.4 Equitable Relief. Notwithstanding the foregoing, either party may seek injunctive or other equitable relief in any court of competent jurisdiction to prevent the actual or threatened infringement, misappropriation, or violation of intellectual property rights or confidential information.

14.5 Small Claims. Either party may bring an individual action in small claims court for disputes within that court's jurisdictional limits.

15. General Provisions

15.1 Governing Law. These Terms shall be governed by and construed in accordance with the laws of the State of Delaware, without regard to its conflict of laws principles.

15.2 Entire Agreement. These Terms, together with the Privacy Policy, constitute the entire agreement between you and us regarding the Service and supersede all prior or contemporaneous agreements, understandings, or representations.

15.3 Severability. If any provision of these Terms is held to be unenforceable, that provision shall be reformed to the minimum extent necessary to make it enforceable, and the remaining provisions shall continue in full force and effect.

15.4 Waiver. No waiver of any provision of these Terms shall be effective unless in writing. No failure or delay in exercising any right shall constitute a waiver of that right.

15.5 Assignment. You may not assign or transfer these Terms without our prior written consent. We may assign these Terms without restriction, including in connection with a merger, acquisition, reorganization, or sale of assets.

15.6 Force Majeure. Neither party shall be liable for any failure or delay in performance due to causes beyond its reasonable control.

15.7 Notices. We may provide notices to you through the Service or through any other commercially reasonable means. It is your responsibility to ensure any contact information you have provided is current.

15.8 Export Compliance. You shall not use, export, or re-export the Service in violation of any applicable export control laws or regulations.

15.9 Age Requirement. The Service is intended for users who are at least eighteen (18) years of age. By using the Service, you represent that you are at least 18 years old.

15.10 No Third-Party Beneficiaries. These Terms do not create any third-party beneficiary rights.

16. Contact Information

If you have any questions about these Terms, please contact us at: howdy@nugget.rocks`;

export const PP_TEXT = `NUGGET
PRIVACY POLICY
Last Updated: 4/30/2026

This Privacy Policy describes how the operators of Nugget ("we," "us," or "our") collect, use, disclose, and handle information in connection with the Nugget application (the "Service"). This Privacy Policy is incorporated into and subject to our Terms of Service.

1. Information We Collect

1.1 Information You Provide

• API Keys and Credentials: If the Service requires you to provide your own API keys for any Third-Party Service, those keys are stored locally on your device using operating system security features.

• Session Planning Data: Context, agenda items, attached files, URLs, and other materials you upload or enter into the Service.

• Audio Data: Audio captured from your device's microphone and system audio during recorded sessions. Audio is streamed directly from your device to the transcription provider and does not transit through our servers.

• User Settings and Preferences: Configuration choices you make within the Service, such as a name for email sign-offs (if you choose to enter one) and feature settings.

• Feedback and Communications: Any feedback, questions, or communications you send to us directly.

• Future Account Information: The Service does not currently require registration or collect name or email address. If we introduce user accounts in the future, we may collect additional information such as name and email, and will update this Privacy Policy accordingly.

1.2 Information Generated by the Service

• Transcripts: Text transcriptions generated from audio by Third-Party transcription services. Stored locally on your device.

• AI-Generated Content: Coaching nudges, guidance cards, audits, summaries, email drafts, and other outputs generated by AI models. To generate this content, transcript excerpts and session context are transmitted from your device through our server infrastructure to AI model providers. Our server relays these requests but is not designed to log, store, or retain the content. AI-generated outputs are stored locally on your device.

• Session Metadata: Timestamps, duration, speaker attribution data, and other technical metadata. Stored locally on your device.

1.3 Information Collected Automatically

• Installation Identifier: A persistent anonymous identifier (UUID) generated on first use of the Service. This identifier is used to associate usage metrics with an installation. It does not contain or link to your name, email, or other personally identifiable information. This identifier may constitute personal information under certain privacy laws (such as CCPA).

• Usage Metrics: If you have not opted out, anonymous usage metrics are collected, including feature usage events, session counts and durations, and general interaction patterns. Usage metrics do not include transcript content, nudge text, audit content, or any substantive session data. Metrics collection is enabled by default; you are presented with a disclosure on first use and may opt out by contacting us at howdy@nugget.rocks or through any opt-out mechanism provided in the Service.

• Device and Environment Information: Operating system, OS version, and application version.

• Error and Diagnostic Data: Crash reports, error logs, and performance data.

• Meeting Detection Data: The Service may scan window titles of active applications and active application processes on your device to detect whether a meeting application is active. This data is used solely for meeting detection, is processed locally, and is not stored or transmitted to our servers.

2. How We Use Your Information

We use the information we collect for the following purposes:

• Providing and Operating the Service: Processing audio, relaying AI requests through our server infrastructure, generating outputs, and enabling all features of the Service.

• Improving and Developing: Analyzing anonymous usage metrics to improve features, fix issues, and develop new functionality.

• De-Identified Data: We may create de-identified, anonymized data derived from your use of the Service. Such de-identified data may be used for any lawful commercial purpose, including improving the Service, training machine learning models, conducting research, developing new products, and providing data products to third parties. You may opt out of the creation of de-identified data from your Content by contacting us at howdy@nugget.rocks, subject to any technical limitations.

• Communications: Responding to your inquiries and providing notices about the Service.

• Legal and Safety: Complying with legal obligations, enforcing our Terms, and protecting rights, property, or safety.

3. How Your Data is Processed and Stored

3.1 Data Storage

Session data — including transcripts, audits, nudges, guidance cards, and session metadata — is currently stored locally on your device. Anonymous usage metrics are transmitted to and stored on our server. Our data storage practices may evolve as the Service develops.

3.2 Data in Transit

The following data flows occur during normal use of the Service:

• Audio streams directly from your device to the transcription provider. Audio does not pass through our servers.

• AI requests containing transcript excerpts and session context are relayed through our server to AI model providers. Our server routes these requests but is not designed to log, store, or retain the content.

• Anonymous usage metrics (if not opted out) are transmitted to our server.

All data in transit is transmitted using encryption (TLS). We select Third-Party Service providers that we believe maintain reasonable data handling practices, but we do not control and are not responsible for the data handling, security, or retention practices of any Third-Party Service provider.

3.3 Data Retention

Session data stored locally on your device is retained until you delete it. Anonymous usage metrics and de-identified data may be retained indefinitely.

4. How We Share Your Information

We may share information in the following circumstances:

• Third-Party Service Providers: We transmit data to third-party transcription and AI providers as necessary to operate the Service, as described in Section 3.2.

• De-Identified Data: We may share, license, sell, or otherwise commercialize de-identified data as described in Section 2.

• Legal Requirements: We may disclose information if required by law, regulation, legal process, or governmental request, or if we believe disclosure is necessary to protect rights, property, or safety.

• Business Transfers: In connection with any merger, acquisition, reorganization, or sale of assets, your information may be transferred to the acquiring entity.

• With Your Consent: We may share information with your explicit consent for purposes not described in this Privacy Policy.

5. Data Security

We implement commercially reasonable security measures appropriate to the nature of the data we handle. These include encryption of data in transit, use of operating system security features for credential storage, and exclusion of the coaching overlay from screen capture to prevent session data from being visible during screen shares. No method of transmission or storage is completely secure. While we strive to protect your information, we cannot guarantee absolute security. You are responsible for maintaining the security of your device.

6. Your Rights and Choices

• Data Access and Control: Session data is currently stored locally on your device. You have direct access to and control over this data, including the ability to delete sessions through the application.

• Usage Metrics Opt-Out: You may opt out of anonymous usage metrics collection by contacting us at howdy@nugget.rocks or through any opt-out mechanism provided in the Service.

• De-Identified Data Opt-Out: You may opt out of the creation of de-identified data from your Content by contacting us at howdy@nugget.rocks, subject to any technical limitations.

• Data Deletion: You may contact us at howdy@nugget.rocks to request deletion of any data we hold about you on our servers (such as usage metrics). We will process such requests within a commercially reasonable timeframe.

7. California Privacy Rights (CCPA/CPRA)

If you are a California resident, you have certain rights under the California Consumer Privacy Act, as amended. These include the right to know what personal information we collect and how we use it, the right to request deletion of your personal information, and the right to not be discriminated against for exercising your privacy rights. The persistent installation identifier described in Section 1.3 may constitute personal information under CCPA. We may create and commercialize de-identified data as described in this Privacy Policy. To exercise your rights, contact us at howdy@nugget.rocks.

8. International Users

The Service is operated from the United States. If you access the Service from outside the United States, you understand and consent to the transfer and processing of your information in the United States and other jurisdictions, which may have different data protection laws than your jurisdiction.

9. Children's Privacy

The Service is not intended for individuals under the age of 18. We do not knowingly collect personal information from children under 18.

10. Changes to This Privacy Policy

We may update this Privacy Policy from time to time. We will use commercially reasonable efforts to notify you of material changes through the Service or other available means. Your continued use of the Service after any such modification constitutes acceptance of the updated Privacy Policy.

11. Contact Us

If you have any questions regarding this Privacy Policy, please contact us at: howdy@nugget.rocks`;
